//! The film hook (feature `film`, `tir-app --film`): the whole app drawn off-screen, one frame
//! per request, for the how-to videos. A driver in another process writes one JSON request per
//! line on stdin; each frame is answered with one JSON line on stdout, and with its pixels when
//! asked. The app has its own clock (frame n is at n / fps), opens no window or dialog, and
//! nothing leaves the machine. Protocol: docs/tuts/FILM-PROTOCOL.md. Why and how:
//! docs/build/ADR-film-hook.md.

mod report;

pub(crate) use report::{Part, mark_part, mark_pin, mark_title};

use crate::ui_shots::Shots;
use egui::{Event, Key, Modifiers, MouseWheelUnit, PointerButton, Pos2, ViewportCommand, vec2};
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The protocol's number, in the hello; the driver refuses a hook whose number differs.
pub(crate) const PROTOCOL: u32 = 1;

/// `film/commit.txt` as built: `git archive` replaces its `$Format:%h$` with the short hash
/// (`export-subst` in `.gitattributes`); in a checkout it stays as it is.
const COMMIT_FILE: &str = include_str!("film/commit.txt");

/// The commit the hook was built from: the hash `git archive` put in `commit.txt`, else
/// `TIR_FILM_COMMIT` at build time, else "unknown".
fn commit_of<'a>(file: &'a str, env: Option<&'a str>) -> &'a str {
    let file = file.trim();
    if file.is_empty() || file.starts_with("$Format") {
        env.unwrap_or("unknown")
    } else {
        file
    }
}

/// The hook is running: the guards below are on.
static RUNNING: AtomicBool = AtomicBool::new(false);
/// The film clock's now (see [`crate::clock::now`]).
static CLOCK: Mutex<Option<Instant>> = Mutex::new(None);
/// The film clock's time since the take began, in nanoseconds (see [`stamp`]).
static STAMP: AtomicU64 = AtomicU64::new(0);
/// The dialog the app is waiting on.
static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);
/// Folders the app asked to show since the last frame's reply.
static OPENED: Mutex<Vec<String>> = Mutex::new(vec![]);
/// The start-up values, read once by [`start`].
static VALUES: OnceLock<crate::dev::Film> = OnceLock::new();

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// `--film` is on the command line.
pub(crate) fn asked() -> bool {
    std::env::args().skip(1).any(|a| a == "--film")
}

/// Read the start-up values once; what is wrong goes to stderr and the app exits 2 before
/// drawing anything.
pub(crate) fn start() -> Result<(), ExitCode> {
    match crate::dev::Film::read() {
        Ok(v) => {
            let _ = VALUES.set(v);
            Ok(())
        }
        Err(e) => {
            eprintln!("tir-film: {e}");
            Err(ExitCode::from(2))
        }
    }
}

/// The take: the hello, then requests until quit, a Close from the app, or stdin's end.
pub(crate) fn run() -> anyhow::Result<()> {
    let v = VALUES
        .get()
        .cloned()
        .ok_or_else(|| anyhow::anyhow!("the film hook's values were not read"))?;
    let px = vec2(v.size[0] as f32, v.size[1] as f32);
    let mut rs = None;
    let film = Film::start(
        || {
            rs = Some(device());
            rs.as_ref()?
                .as_ref()
                .ok()
                .map(|rs| Shots::on(rs.clone(), px / v.scale, v.scale))
        },
        v.fps,
        v.light,
    );
    let Some(mut film) = film else {
        return Err(match rs {
            Some(Err(e)) => e,
            _ => anyhow::anyhow!(crate::platform::NO_GPU),
        });
    };
    let mut out = std::io::stdout().lock();
    writeln!(
        out,
        r#"{{"hello": "tir-film", "protocol": {PROTOCOL}, "commit": {}, "size": [{}, {}], "scale": {}, "fps": {}}}"#,
        json!(commit_of(COMMIT_FILE, option_env!("TIR_FILM_COMMIT"))),
        v.size[0],
        v.size[1],
        v.scale,
        v.fps
    )?;
    out.flush()?;
    serve(&mut film, std::io::stdin().lock(), out)?;
    Ok(())
}

/// A real high-performance hardware adapter, as the window's: never a software one.
fn device() -> anyhow::Result<egui_wgpu::RenderState> {
    let instance = wgpu::Instance::new(tir_hal::instance_descriptor());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .map_err(|e| anyhow::anyhow!("{}\n\n({e})", crate::platform::NO_GPU))?;
    anyhow::ensure!(
        adapter.get_info().device_type != wgpu::DeviceType::Cpu,
        "{}",
        crate::platform::NO_GPU
    );
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("tir device"),
        required_limits: adapter.limits(),
        ..Default::default()
    }))?;
    Ok(crate::ui_shots::render_state(
        &instance, &adapter, &device, &queue,
    ))
}

/// Answer requests from `input` on `out` until quit, a Close from the app, or the input's end.
pub(crate) fn serve(
    film: &mut Film,
    mut input: impl BufRead,
    mut out: impl Write,
) -> std::io::Result<()> {
    let mut line = vec![];
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let step = match std::str::from_utf8(&line) {
            Ok(l) => film.handle(l),
            Err(_) => error("the line is not UTF-8"),
        };
        match step {
            Step::Quit => return Ok(()),
            Step::Reply(v, pixels) => {
                writeln!(out, "{v}")?;
                if let Some(p) = pixels {
                    out.write_all(&p)?;
                }
                out.flush()?;
            }
        }
        if film.ended {
            return Ok(());
        }
    }
}

/// What a request comes to.
pub(crate) enum Step {
    /// One reply line, and the frame's RGBA pixels after it when it was grabbed.
    Reply(Value, Option<Vec<u8>>),
    /// The take ends; no reply.
    Quit,
}

fn error(what: impl Into<String>) -> Step {
    Step::Reply(json!({"error": what.into()}), None)
}

/// A dialog's kind, as the reply's `dialog` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    OpenFile,
    // Kept for the protocol: no dialog in the app picks several files yet.
    #[allow(dead_code)]
    OpenFiles,
    Folder,
    Save,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::OpenFile => "open_file",
            Kind::OpenFiles => "open_files",
            Kind::Folder => "folder",
            Kind::Save => "save",
        }
    }
}

/// A dialog the app is waiting on, and where its answer goes.
struct Waiting {
    kind: Kind,
    title: String,
    filters: Vec<(String, Vec<String>)>,
    reply: Sender<Option<Vec<PathBuf>>>,
}

/// The driver's answer to a dialog, waited for on the dialog's worker thread.
pub(crate) struct Answer(Receiver<Option<Vec<PathBuf>>>);

impl Answer {
    /// The one path picked; `None` when the dialog was cancelled (or the take ended).
    pub(crate) fn one(self) -> Option<PathBuf> {
        self.0.recv().ok().flatten()?.into_iter().next()
    }
}

/// Under the hook, the dialog `kind` asked of the driver instead of the system (the frame
/// replies name it until it is answered); `None` when the hook is not running. Called on the
/// UI thread, so the frame that asked already names it.
pub(crate) fn dialog(
    kind: Kind,
    title: &str,
    filters: Vec<(String, Vec<String>)>,
) -> Option<Answer> {
    if !RUNNING.load(Ordering::SeqCst) {
        return None;
    }
    let (reply, rx) = channel();
    // A dialog asked over another cancels the first (its sender is dropped).
    *lock(&WAITING) = Some(Waiting {
        kind,
        title: title.to_string(),
        filters,
        reply,
    });
    Some(Answer(rx))
}

/// Under the hook, `what` (a folder to show) is reported in the next frame's `opened` instead
/// of being opened; false when the hook is not running.
pub(crate) fn opened(what: String) -> bool {
    if !RUNNING.load(Ordering::SeqCst) {
        return false;
    }
    lock(&OPENED).push(what);
    true
}

/// The hook is running.
pub(crate) fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// The film clock's now, while the hook runs.
pub(crate) fn clock_now() -> Option<Instant> {
    if !RUNNING.load(Ordering::SeqCst) {
        return None;
    }
    *lock(&CLOCK)
}

/// Under the hook, the film clock's time since the take began in nanoseconds, for what would
/// otherwise read the wall clock's date (the "New seeds" salt, a preset's staging folder), so
/// two takes match; `None` when the hook is not running.
pub(crate) fn stamp() -> Option<u64> {
    RUNNING
        .load(Ordering::SeqCst)
        .then(|| STAMP.load(Ordering::SeqCst))
}

/// The app under the hook, frame by frame.
pub(crate) struct Film {
    pub(crate) shots: Shots,
    fps: u32,
    /// The take's folder (`TIR_HOME`) in canonical form: answers to dialogs must be inside it.
    home: PathBuf,
    /// The next frame's number.
    n: u64,
    /// The film clock's time 0.
    base: Instant,
    /// The modifiers held, as the last event that carried them said.
    mods: Modifiers,
    /// The app sent Close: the take ends after this reply.
    ended: bool,
    /// The lesson step's check as last worked out.
    check: report::CheckCache,
}

impl Film {
    /// Turn the guards on, then make the app (`make`, `None` without a device) under them:
    /// the assistant reads no key even while it starts.
    pub(crate) fn start(
        make: impl FnOnce() -> Option<Shots>,
        fps: u32,
        light: bool,
    ) -> Option<Film> {
        let base = Instant::now();
        *lock(&CLOCK) = Some(base);
        lock(&OPENED).clear();
        *lock(&WAITING) = None;
        tir_ai::offline::set(true);
        RUNNING.store(true, Ordering::SeqCst);
        let Some(shots) = make() else {
            end();
            return None;
        };
        shots.ctx.set_theme(if light {
            egui::Theme::Light
        } else {
            egui::Theme::Dark
        });
        shots.ctx.enable_accesskit();
        Some(Film {
            shots,
            fps,
            home: {
                let home = crate::tir_home();
                canonical(&home).unwrap_or(home)
            },
            n: 0,
            base,
            mods: Modifiers::NONE,
            ended: false,
            check: None,
        })
    }

    /// One request line.
    pub(crate) fn handle(&mut self, line: &str) -> Step {
        let v: Value = match serde_json::from_str(line.trim()) {
            Ok(v) => v,
            Err(e) => return error(format!("not a JSON line: {e}")),
        };
        let Some((name, body)) = one_key(&v) else {
            return error("a request is one object with one key");
        };
        match name {
            "frame" => match self.frame(body) {
                Ok(s) => s,
                Err(e) => error(e),
            },
            "dialog" => Step::Reply(
                match self.answer(body) {
                    Ok(()) => json!({"ok": true}),
                    Err(e) => json!({"error": e}),
                },
                None,
            ),
            "project" => self.camera(report::project(&self.shots, body)),
            "unproject" => self.camera(report::unproject(&self.shots, body)),
            "quit" if body == &Value::Bool(true) => Step::Quit,
            "quit" => error("quit is true"),
            _ => error(format!("unknown request \"{name}\"")),
        }
    }

    /// Advance the clock one frame and draw it with `body`'s events. A bad event changes
    /// nothing: the frame is not drawn and the clock stays.
    fn frame(&mut self, body: &Value) -> Result<Step, String> {
        let o = body.as_object().ok_or("a frame is an object")?;
        if let Some(k) = o.keys().find(|k| !matches!(k.as_str(), "events" | "grab")) {
            return Err(format!("unknown key \"{k}\" in a frame"));
        }
        let events = match body.get("events") {
            None | Some(Value::Null) => &vec![],
            Some(Value::Array(a)) => a,
            Some(_) => return Err("events is a list".into()),
        };
        let grab = match body.get("grab") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err("grab is true or false".into()),
        };
        let mut mods = self.mods;
        let mut input = vec![];
        for e in events {
            event(e, self.shots.ppp, &mut mods, &mut input)?;
        }
        self.mods = mods;
        let t = self.n as f64 / self.fps as f64;
        let since = Duration::from_secs_f64(t);
        *lock(&CLOCK) = Some(self.base + since);
        STAMP.store(since.as_nanos() as u64, Ordering::SeqCst);
        report::clear();
        let (out, commands) = self.shots.run(t, 1.0 / self.fps as f32, input);
        let pixels = self.shots.draw(grab).map(|(_, _, p)| p);
        let (opened, copied, commands, close) = platform_report(out, &commands);
        let (a11y, texts, state) = self.frame_report();
        let reply = json!({
            "frame": self.n,
            "t": t,
            "a11y": a11y,
            "texts": texts,
            "state": state,
            "dialog": waiting(),
            "opened": opened,
            "copied": copied,
            "commands": commands,
        });
        self.n += 1;
        self.ended |= close;
        Ok(Step::Reply(reply, pixels))
    }

    /// The frame's `a11y`, `texts` and `state` (contract section 7).
    fn frame_report(&mut self) -> (Value, Value, Value) {
        (
            report::a11y(&self.shots),
            report::texts(&self.shots),
            report::state(&self.shots, &mut self.check),
        )
    }

    /// A `project` or `unproject` reply; before the first frame there is nothing to aim at.
    fn camera(&self, reply: Result<Value, String>) -> Step {
        if self.n == 0 {
            return error("no frame has been drawn yet");
        }
        match reply {
            Ok(v) => Step::Reply(v, None),
            Err(e) => error(e),
        }
    }

    /// Answer the dialog the app is waiting on; a path outside the take's folder is refused
    /// and the dialog keeps waiting.
    fn answer(&self, body: &Value) -> Result<(), String> {
        let mut w = lock(&WAITING);
        let kind = w.as_ref().ok_or("no dialog is waiting")?.kind;
        let (how, v) = one_key(body).ok_or("a dialog answer is one object with one key")?;
        let text = |v: &Value| {
            v.as_str()
                .map(PathBuf::from)
                .ok_or(format!("{how} is a path"))
        };
        let paths = match (how, kind) {
            ("cancel", _) => None,
            ("files", Kind::OpenFile | Kind::OpenFiles) => {
                let list = v.as_array().ok_or("files is a list of paths")?;
                let paths = list.iter().map(text).collect::<Result<Vec<_>, _>>()?;
                if paths.is_empty() || (kind == Kind::OpenFile && paths.len() != 1) {
                    return Err(format!(
                        "the {} dialog takes {} path",
                        kind.name(),
                        if kind == Kind::OpenFile {
                            "one"
                        } else {
                            "at least one"
                        }
                    ));
                }
                Some(paths)
            }
            ("folder", Kind::Folder) | ("save", Kind::Save) => Some(vec![text(v)?]),
            ("files" | "folder" | "save", _) => {
                return Err(format!("the dialog waiting is {}, not {how}", kind.name()));
            }
            _ => return Err(format!("unknown dialog answer \"{how}\"")),
        };
        for p in paths.iter().flatten() {
            if !inside(&self.home, p) {
                return Err(format!(
                    "{} is outside TIR_HOME ({})",
                    p.display(),
                    self.home.display()
                ));
            }
        }
        if let Some(waiting) = w.take() {
            let _ = waiting.reply.send(paths);
        }
        Ok(())
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        end();
    }
}

/// The guards off again (the hook's tests; a real take simply exits).
fn end() {
    RUNNING.store(false, Ordering::SeqCst);
    tir_ai::offline::set(false);
    *lock(&WAITING) = None;
    lock(&OPENED).clear();
    *lock(&CLOCK) = None;
    STAMP.store(0, Ordering::SeqCst);
    report::clear();
}

/// The one key of an object that has exactly one, and its value.
fn one_key(v: &Value) -> Option<(&str, &Value)> {
    let o = v.as_object().filter(|o| o.len() == 1)?;
    o.iter().next().map(|(k, v)| (k.as_str(), v))
}

/// `p` in canonical form (case, links and junctions settled by the file system): its nearest
/// existing ancestor canonicalised and the components below it put back; `None` when no
/// ancestor can be.
fn canonical(p: &Path) -> Option<PathBuf> {
    let mut rest = vec![];
    let mut at = p;
    loop {
        if let Ok(mut c) = std::fs::canonicalize(at) {
            c.extend(rest.iter().rev());
            return Some(c);
        }
        rest.push(at.file_name()?);
        at = at.parent()?;
    }
}

/// `p` is an absolute path in `home` (canonical, see [`canonical`]), with no `..` on the way,
/// and still there once its links are followed.
fn inside(home: &Path, p: &Path) -> bool {
    p.is_absolute()
        && !p.components().any(|c| c == Component::ParentDir)
        && canonical(p).is_some_and(|c| c.starts_with(home))
}

/// The dialog waiting, as the reply names it; `null` when none is.
fn waiting() -> Value {
    lock(&WAITING).as_ref().map_or(Value::Null, |w| {
        json!({
            "kind": w.kind.name(),
            "title": w.title,
            "filters": w.filters.iter().map(|(name, ext)| json!({"name": name, "extensions": ext})).collect::<Vec<_>>(),
            "folder": Value::Null,
        })
    })
}

/// What the frame asked of the platform and the window, reported and never acted on:
/// folders and links opened, text copied, window commands, and whether one was Close.
fn platform_report(
    out: egui::PlatformOutput,
    commands: &[ViewportCommand],
) -> (Vec<String>, Option<String>, Vec<String>, bool) {
    let mut opened = std::mem::take(&mut *lock(&OPENED));
    let mut copied = None;
    for c in out.commands {
        match c {
            egui::OutputCommand::CopyText(t) => copied = Some(t),
            egui::OutputCommand::OpenUrl(u) => opened.push(u.url),
            egui::OutputCommand::CopyImage(_) => {}
        }
    }
    let close = commands.iter().any(|c| matches!(c, ViewportCommand::Close));
    let commands = commands.iter().map(|c| format!("{c:?}")).collect();
    (opened, copied, commands, close)
}

/// One event from the driver into egui's, positions divided by `ppp`. Modifiers it carries
/// become `mods` (egui keeps them for the frames between); Ctrl+C and Ctrl+X also copy and
/// cut, as the window's keyboard does.
fn event(e: &Value, ppp: f32, mods: &mut Modifiers, out: &mut Vec<Event>) -> Result<(), String> {
    let (name, b) = one_key(e).ok_or("an event is one object with one key")?;
    let num = |k: &str| {
        b.get(k)
            .and_then(Value::as_f64)
            .map(|v| v as f32)
            .ok_or(format!("{name} needs a number \"{k}\""))
    };
    let flag = |k: &str| {
        b.get(k)
            .and_then(Value::as_bool)
            .ok_or(format!("{name} needs true or false \"{k}\""))
    };
    let text = |k: &str| {
        b.get(k)
            .and_then(Value::as_str)
            .map(String::from)
            .ok_or(format!("{name} needs a string \"{k}\""))
    };
    let pos = || -> Result<Pos2, String> { Ok(Pos2::new(num("x")? / ppp, num("y")? / ppp)) };
    let mut held = |out: &mut Vec<Event>| -> Result<Modifiers, String> {
        if let Some(m) = b.get("modifiers") {
            let m = modifiers(m)?;
            if m != *mods {
                out.push(Event::ModifiersChanged(m));
                *mods = m;
            }
        }
        Ok(*mods)
    };
    match name {
        "pointer_moved" => out.push(Event::PointerMoved(pos()?)),
        "pointer_button" => {
            let pos = pos()?;
            let button = match text("button")?.as_str() {
                "Primary" => PointerButton::Primary,
                "Secondary" => PointerButton::Secondary,
                "Middle" => PointerButton::Middle,
                other => return Err(format!("unknown button \"{other}\"")),
            };
            let pressed = flag("pressed")?;
            let modifiers = held(out)?;
            out.push(Event::PointerButton {
                pos,
                button,
                pressed,
                modifiers,
            });
        }
        "wheel" => {
            let unit = match text("unit")?.as_str() {
                "Line" => MouseWheelUnit::Line,
                "Point" => MouseWheelUnit::Point,
                "Page" => MouseWheelUnit::Page,
                other => return Err(format!("unknown wheel unit \"{other}\"")),
            };
            let mut delta = vec2(num("dx")?, num("dy")?);
            if unit == MouseWheelUnit::Point {
                delta /= ppp;
            }
            let modifiers = held(out)?;
            out.push(Event::MouseWheel {
                unit,
                delta,
                phase: egui::TouchPhase::Move,
                modifiers,
            });
        }
        "mouse_moved" => out.push(Event::MouseMoved(vec2(num("dx")?, num("dy")?))),
        "key" => {
            let name = text("key")?;
            let key = Key::ALL
                .iter()
                .copied()
                .find(|k| format!("{k:?}") == name)
                .ok_or(format!("unknown key \"{name}\""))?;
            let pressed = flag("pressed")?;
            let modifiers = held(out)?;
            out.push(Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers,
            });
            if pressed && modifiers.command {
                match key {
                    Key::C => out.push(Event::Copy),
                    Key::X => out.push(Event::Cut),
                    _ => {}
                }
            }
        }
        "text" => out.push(Event::Text(text("text")?)),
        "paste" => out.push(Event::Paste(text("text")?)),
        // Only the keys held change, as when Shift goes down frames before a click (T-014).
        "modifiers" => {
            let m = modifiers(b)?;
            if m != *mods {
                out.push(Event::ModifiersChanged(m));
                *mods = m;
            }
        }
        _ => return Err(format!("unknown event \"{name}\"")),
    }
    Ok(())
}

/// egui's modifiers from `{"alt", "ctrl", "shift", "mac_cmd", "command"}`; a key left out is
/// not held.
fn modifiers(m: &Value) -> Result<Modifiers, String> {
    let o = m.as_object().ok_or("modifiers is an object")?;
    let held = |k: &str| match o.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(format!("modifiers \"{k}\" is true or false")),
    };
    Ok(Modifiers {
        alt: held("alt")?,
        ctrl: held("ctrl")?,
        shift: held("shift")?,
        mac_cmd: held("mac_cmd")?,
        command: held("command")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::{Poll, wait};

    /// A take on the test binary's device, 1600×1000 pixels at 1.25 pixels per point.
    fn take(fps: u32) -> Option<Film> {
        Film::start(
            || Shots::scaled(vec2(1600.0, 1000.0), 1.25, None),
            fps,
            false,
        )
    }

    fn reply(s: Step) -> (Value, Option<Vec<u8>>) {
        match s {
            Step::Reply(v, p) => (v, p),
            Step::Quit => panic!("no reply"),
        }
    }

    fn frame(f: &mut Film, events: Value) -> Value {
        reply(f.handle(&json!({"frame": {"events": events}}).to_string())).0
    }

    /// Frames until `text` is drawn, at most `n`: how many it took.
    fn frames_until(f: &mut Film, text: &str, n: usize) -> Option<usize> {
        (1..=n).find(|_| {
            frame(f, json!([]));
            f.shots.texts().iter().any(|(t, _, _)| t == text)
        })
    }

    #[test]
    fn frame_n_is_at_n_over_fps_and_a_bad_line_changes_nothing() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = take(30) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        for bad in [
            "nonsense".to_string(),
            json!({"frame": {"events": [{"warp": {}}]}}).to_string(),
            json!({"frame": {"events": [{"key": {"key": "NoSuchKey", "pressed": true}}]}}).to_string(),
            json!({"frame": {"events": [{"pointer_button": {"x": 1, "y": 1, "button": "Fourth", "pressed": true}}]}}).to_string(),
            json!({"frame": 1, "quit": true}).to_string(),
            json!({"fly": true}).to_string(),
            json!({"frame": 1}).to_string(),
            json!({"frame": "x"}).to_string(),
            json!({"frame": null}).to_string(),
            json!({"frame": [{"grab": true}]}).to_string(),
            json!({"frame": {"grabs": true}}).to_string(),
            json!({"frame": {"events": [], "extra": 1}}).to_string(),
            json!({"dialog": 1}).to_string(),
            json!({"dialog": {"cancel": true, "folder": "x"}}).to_string(),
            json!({"quit": false}).to_string(),
            json!({"quit": 1}).to_string(),
            json!({"quit": "yes"}).to_string(),
            json!({"quit": null}).to_string(),
            json!({"quit": {}}).to_string(),
        ] {
            let (v, p) = reply(f.handle(&bad));
            assert!(v["error"].is_string(), "{bad}: {v}");
            assert!(p.is_none());
        }
        assert_eq!(f.n, 0, "no frame was drawn for a bad line");
        assert!(
            reply(f.handle(r#"{"project": [[0, 0]]}"#)).0["error"].is_string(),
            "nothing to aim at before the first frame"
        );
        for n in 0..5u64 {
            let v = frame(&mut f, json!([]));
            assert_eq!(v["frame"], n);
            assert_eq!(v["t"].as_f64(), Some(n as f64 / 30.0), "exactly n / fps");
            for k in [
                "a11y", "texts", "state", "dialog", "opened", "copied", "commands",
            ] {
                assert!(v.get(k).is_some(), "{k} in {v}");
            }
        }
        // The film clock is the app's clock too.
        let at = crate::clock::now();
        assert_eq!(at - f.base, Duration::from_secs_f64(4.0 / 30.0));
        let (v, p) = reply(f.handle(r#"{"frame": {"events": [], "grab": true}}"#));
        assert_eq!(v["frame"], 5);
        let p = p.expect("the pixels follow a grab");
        assert_eq!(p.len(), 1600 * 1000 * 4);
        assert!(p.chunks(4).all(|px| px[3] == 255), "opaque");
    }

    #[test]
    fn the_commit_comes_from_the_archive_then_the_build_then_unknown() {
        assert_eq!(
            commit_of(
                "2025e5d
",
                Some("abc")
            ),
            "2025e5d"
        );
        assert_eq!(
            commit_of(
                "$Format:%h$
",
                Some("abc")
            ),
            "abc"
        );
        assert_eq!(
            commit_of(
                "$Format:%h$
",
                None
            ),
            "unknown"
        );
        assert_eq!(commit_of("", None), "unknown");
        // This checkout is not an archive: the file still holds the placeholder.
        assert!(COMMIT_FILE.trim().starts_with("$Format"), "{COMMIT_FILE}");
    }

    #[test]
    fn a_tooltip_appears_after_the_same_number_of_frames_each_take() {
        let _one = crate::test_support::one_app_at_a_time();
        let mut counts = vec![];
        for _ in 0..2 {
            let Some(mut f) = take(30) else {
                eprintln!("no wgpu adapter: skipping");
                return;
            };
            f.shots.app.picker.open = false;
            for _ in 0..5 {
                frame(&mut f, json!([]));
            }
            let (_, r, _) = f
                .shots
                .texts()
                .into_iter()
                .find(|(t, _, _)| t == "Assistant")
                .expect("the Assistant switch is drawn");
            let p = r.center().to_vec2() * f.shots.ppp;
            frame(&mut f, json!([{"pointer_moved": {"x": p.x, "y": p.y}}]));
            counts.push(frames_until(
                &mut f,
                "Ask for changes in plain language",
                120,
            ));
        }
        assert!(
            counts[0].is_some_and(|n| n > 2),
            "the tooltip waits: {counts:?}"
        );
        assert_eq!(counts[0], counts[1], "the same frame on both takes");
    }

    #[test]
    fn a_dialog_is_asked_of_the_driver_and_a_path_outside_the_take_is_refused() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = take(30) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        let answer = |f: &mut Film, a: Value| reply(f.handle(&json!({"dialog": a}).to_string())).0;
        assert!(
            answer(&mut f, json!({"cancel": true}))["error"].is_string(),
            "nothing waits"
        );
        assert_eq!(frame(&mut f, json!([]))["dialog"], Value::Null);
        let job = crate::jobs::pick_folder("Open a .tir project folder");
        let v = frame(&mut f, json!([]));
        assert_eq!(
            v["dialog"],
            json!({"kind": "folder", "title": "Open a .tir project folder", "filters": [], "folder": null})
        );
        let home = f.home.clone();
        for bad in [
            json!({"folder": home.parent().unwrap().join("elsewhere")}),
            json!({"folder": home.join("..").join("elsewhere")}),
            json!({"folder": "relative"}),
            json!({"files": [home.join("a.png")]}),
            json!({"open": true}),
            // A sibling that only starts with the take's folder's name.
            json!({"folder": PathBuf::from(format!("{}2", home.display())).join("a")}),
        ] {
            assert!(answer(&mut f, bad.clone())["error"].is_string(), "{bad}");
        }
        // Still waiting, and the app keeps drawing.
        assert!(matches!(job.poll(), Poll::Pending));
        assert_eq!(frame(&mut f, json!([]))["dialog"]["kind"], "folder");
        // Windows paths do not care about case: the same folder in capitals is the take's.
        let picked = home.join("projects").join("hills.tir");
        let picked = if cfg!(windows) {
            PathBuf::from(picked.to_string_lossy().to_uppercase())
        } else {
            picked
        };
        assert_eq!(
            answer(&mut f, json!({"folder": picked})),
            json!({"ok": true})
        );
        assert_eq!(frame(&mut f, json!([]))["dialog"], Value::Null);
        assert!(matches!(wait(&job), Poll::Done(Some(p)) if p == picked));
        // An open-file dialog with its filters; cancelled.
        let job = crate::jobs::pick_file("Choose", &["png".to_string()]);
        let v = frame(&mut f, json!([]));
        assert_eq!(v["dialog"]["kind"], "open_file");
        assert_eq!(
            v["dialog"]["filters"],
            json!([{"name": "Files", "extensions": ["png"]}])
        );
        assert_eq!(answer(&mut f, json!({"cancel": true})), json!({"ok": true}));
        assert!(matches!(wait(&job), Poll::Done(None)));
    }

    #[test]
    fn nothing_leaves_the_machine() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = take(30) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        // A local "Ollama" that would see any connection.
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        server.set_nonblocking(true).unwrap();
        let url = format!("http://{}", server.local_addr().unwrap());
        let t0 = Instant::now();
        let e = tir_ai::ollama_models(&url).unwrap_err();
        assert!(format!("{e:#}").contains("connection failed"), "{e:#}");
        let settings = tir_ai::AiSettings {
            ollama_url: url.clone(),
            ollama_model: "planner".into(),
            ..Default::default()
        };
        let registry = tir_nodes::shared_registry();
        let graph = tir_core::Graph::new();
        let job = tir_ai::Job {
            registry: &registry,
            graph: &graph,
            extent_m: 4000.0,
            height_range: None,
            teaching: false,
        };
        let asked = tir_ai::ask(
            &settings,
            &job,
            &[tir_ai::ChatMessage::user("add hills")],
            None,
        );
        assert!(asked.is_err(), "Ask fails");
        assert!(t0.elapsed() < Duration::from_secs(5), "at once");
        assert!(
            matches!(server.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
            "no connection was made"
        );
        // No key is read: Spark is not set up, whatever the environment says.
        assert!(tir_ai::spark::SparkConfig::discover_in(&[], |_| Some("key".into())).is_none());
        // Open folder only reports.
        let home = f.home.clone();
        crate::platform::open_folder(&home).unwrap();
        assert_eq!(
            frame(&mut f, json!([]))["opened"],
            json!([home.display().to_string()])
        );
        assert_eq!(frame(&mut f, json!([]))["opened"], json!([]));
        // A copy, a link and window commands only report.
        let out = egui::PlatformOutput {
            commands: vec![
                egui::OutputCommand::CopyText("1.0, 2.0, 3.0".into()),
                egui::OutputCommand::OpenUrl(egui::OpenUrl::new_tab("https://example.org")),
            ],
            ..Default::default()
        };
        let (opened, copied, commands, close) =
            platform_report(out, &[ViewportCommand::CursorVisible(false)]);
        assert_eq!(opened, ["https://example.org"]);
        assert_eq!(copied.as_deref(), Some("1.0, 2.0, 3.0"));
        assert_eq!(commands, ["CursorVisible(false)"]);
        assert!(!close);
        // Ctrl+C is a copy, as from the keyboard; the modifiers stay held.
        let (mut mods, mut evs) = (Modifiers::NONE, vec![]);
        let ctrl = json!({"ctrl": true, "command": true});
        event(
            &json!({"key": {"key": "C", "pressed": true, "modifiers": ctrl}}),
            1.25,
            &mut mods,
            &mut evs,
        )
        .unwrap();
        assert_eq!(evs.len(), 3, "{evs:?}");
        assert!(matches!(evs[0], Event::ModifiersChanged(m) if m.command && m.ctrl));
        assert!(matches!(evs[2], Event::Copy));
        evs.clear();
        event(
            &json!({"pointer_moved": {"x": 125, "y": 250}}),
            1.25,
            &mut mods,
            &mut evs,
        )
        .unwrap();
        assert!(matches!(evs[..], [Event::PointerMoved(p)] if p == Pos2::new(100.0, 200.0)));
        assert!(mods.command, "held between events that carry none");
        // Delete on My Presets removes the folder outright: the real Recycle Bin is not reached.
        let root = home.join("presets-under-test");
        let preset = root.join("hills.tir");
        std::fs::create_dir_all(&preset).unwrap();
        std::fs::write(preset.join("project.toml"), "").unwrap();
        crate::presets::delete_preset(&root, &preset).unwrap();
        assert!(!preset.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// Frames (a little apart: cooking is on the wall clock) until the cook has caught up and
    /// the viewport holds the cooked terrain, at most two minutes; the last frame's reply.
    fn cooked(f: &mut Film) -> Value {
        let t0 = Instant::now();
        loop {
            let v = frame(f, json!([]));
            let ready =
                v["state"]["cook"]["busy"] == false && f.shots.app.viewport.surface().is_some();
            if ready || t0.elapsed() > Duration::from_secs(120) {
                // A few more for the view and thumbnails drawn on workers.
                for _ in 0..10 {
                    std::thread::sleep(Duration::from_millis(15));
                    frame(f, json!([]));
                }
                return frame(f, json!([]));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn rect_of(v: &Value) -> egui::Rect {
        let n: Vec<f32> = v
            .as_array()
            .unwrap_or_else(|| panic!("a rect: {v}"))
            .iter()
            .map(|x| x.as_f64().expect("a number") as f32)
            .collect();
        assert_eq!(n.len(), 4, "a rect is 4 numbers: {v}");
        egui::Rect::from_min_max(Pos2::new(n[0], n[1]), Pos2::new(n[2], n[3]))
    }

    #[test]
    fn the_frame_report_names_what_is_drawn_and_a_nodes_parts_are_where_it_is_clicked() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = take(30) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        f.shots.app.picker.open = false;
        f.shots.app.show_graph = true;
        let v = cooked(&mut f);
        let a11y = v["a11y"].as_array().expect("a11y is a list");
        assert!(!a11y.is_empty());
        for k in [
            "id", "role", "name", "value", "toggled", "disabled", "rect", "window",
        ] {
            assert!(a11y.iter().all(|n| n.get(k).is_some()), "{k} on every node");
        }
        a11y.iter().filter(|n| !n["rect"].is_null()).for_each(|n| {
            rect_of(&n["rect"]);
        });
        let texts = v["texts"].as_array().expect("texts is a list");
        assert!(texts.iter().any(|t| t["text"] == "File"), "the menu bar");
        for t in texts {
            rect_of(&t["rect"]);
            rect_of(&t["clip"]);
            assert!(t["cut"].is_boolean());
        }
        let s = &v["state"];
        for k in [
            "mode", "project", "view", "panels", "windows", "picker", "cook", "status", "canvas",
            "extent", "viewport", "editing", "lesson", "replay",
        ] {
            assert!(s.get(k).is_some(), "state.{k} in {s}");
        }
        assert_eq!(s["view"], "graph");
        assert_eq!(s["picker"], false);
        let e = f.shots.app.core.project.meta.extent;
        assert_eq!(
            s["extent"],
            json!({"origin_m": e.origin_m, "size_m": e.size_m})
        );
        let viewport = rect_of(&s["viewport"]["rect"]);
        let canvas = rect_of(&s["canvas"]["rect"]);
        // A node with its title and flags drawn inside its rect, and pins on its edges.
        let nodes = s["canvas"]["nodes"].as_array().expect("nodes");
        let node = nodes
            .iter()
            .find(|n| {
                let p = &n["parts"];
                ["title", "view", "bypass"]
                    .iter()
                    .all(|k| p.get(*k).is_some())
                    && canvas.contains_rect(rect_of(&n["rect"]))
            })
            .unwrap_or_else(|| panic!("a node in full view with its parts: {nodes:?}"));
        let r = rect_of(&node["rect"]);
        for k in ["title", "view", "bypass"] {
            let p = rect_of(&node["parts"][k]);
            assert!(r.expand(1.0).contains_rect(p), "{k} {p:?} inside {r:?}");
        }
        let title = node["title"].as_str().expect("the title as drawn");
        let drawn = rect_of(&node["parts"]["title"]);
        assert!(
            texts.iter().any(|t| t["text"] == title
                && rect_of(&t["rect"]).center().distance(drawn.center()) < 2.0),
            "the title {title} is drawn where its part says"
        );
        for pin in node["pins"].as_array().expect("pins") {
            let c = pin["centre"].as_array().expect("a point");
            let x = c[0].as_f64().unwrap() as f32;
            let edge = if pin["side"] == "input" {
                r.left()
            } else {
                r.right()
            };
            assert!((x - edge).abs() < 20.0, "pin {pin} on the {edge} edge");
            assert!(pin["name"].is_string() && pin["kind"].is_string());
        }
        // Its Bypass flag, clicked where the report says it is, toggles.
        let id = node["id"].clone();
        let bypassed = node["flags"]["bypass"].as_bool().expect("a flag");
        let c = rect_of(&node["parts"]["bypass"]).center();
        let at = json!({"x": c.x, "y": c.y});
        let press = |p: bool| json!([{"pointer_button": {"x": c.x, "y": c.y, "button": "Primary", "pressed": p}}]);
        frame(&mut f, json!([{"pointer_moved": at}]));
        frame(&mut f, press(true));
        frame(&mut f, press(false));
        let v = frame(&mut f, json!([]));
        let after = v["state"]["canvas"]["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|n| n["id"] == id)
            .map(|n| n["flags"]["bypass"].clone());
        assert_eq!(after, Some(json!(!bypassed)), "the click toggled Bypass");
        assert!(viewport.width() > 0.0);
    }

    #[test]
    fn a_click_on_a_nodes_view_flag_shows_it_and_a_second_click_stops() {
        // As FiavaionTuts' take (T-016): Standard mode, a copy of Caldera, 2560×1440 at 1.5.
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = Film::start(|| Shots::scaled(vec2(2560.0, 1440.0), 1.5, None), 30, false)
        else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        f.shots.app.core.set_mode(crate::Mode::Standard);
        f.shots.app.picker.open = false;
        f.shots
            .open(crate::project_io::Replace::Scene("caldera".into()));
        f.shots.app.show_graph = true;
        let v = cooked(&mut f);
        let node = v["state"]["canvas"]["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .find(|n| n["type"] == "landscape_erosion")
            .cloned()
            .expect("Caldera's Landscape Erosion on the canvas");
        let id = node["id"].clone();
        let c = rect_of(&node["parts"]["view"]).center();
        let flag = |f: &mut Film| {
            let v = frame(f, json!([]));
            v["state"]["canvas"]["nodes"]
                .as_array()
                .unwrap()
                .iter()
                .find(|n| n["id"] == id)
                .map(|n| n["flags"]["view"].clone())
        };
        assert_eq!(flag(&mut f), Some(json!(false)));
        let press = |p: bool| json!([{"pointer_button": {"x": c.x, "y": c.y, "button": "Primary", "pressed": p}}]);
        for want in [true, false] {
            // Glide in from below-left over 12 frames and dwell 2, as the take does.
            for i in 1..=12 {
                let t = i as f32 / 12.0;
                let (x, y) = (c.x - 330.0 * (1.0 - t), c.y - 280.0 * (1.0 - t));
                frame(&mut f, json!([{"pointer_moved": {"x": x, "y": y}}]));
            }
            frame(&mut f, json!([]));
            frame(&mut f, json!([]));
            frame(&mut f, press(true));
            frame(&mut f, press(false));
            assert_eq!(flag(&mut f), Some(json!(want)), "the click set View {want}");
        }
    }

    #[test]
    fn shift_held_on_its_own_before_a_drag_box_selects_the_nodes_inside() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = take(30) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        let app = &mut f.shots.app;
        app.picker.open = false;
        app.show_graph = true;
        app.core.set_mode(crate::Mode::Advanced);
        app.core.load_project(tir_project::Project::new("Box"));
        let a = app.core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let b = app.core.add_node("fractal_noise", [300.0, 0.0]).unwrap();
        app.core.mark_saved();
        let v = cooked(&mut f);
        let canvas = rect_of(&v["state"]["canvas"]["rect"]);
        let nodes = v["state"]["canvas"]["nodes"].as_array().expect("nodes");
        assert_eq!(nodes.len(), 2);
        let around = nodes
            .iter()
            .map(|n| rect_of(&n["rect"]))
            .reduce(|x, y| x.union(y))
            .unwrap()
            .expand(30.0);
        assert!(canvas.contains_rect(around), "{around:?} inside {canvas:?}");
        let (from, to) = (around.min, around.max);
        let shift = |on: bool| json!({"shift": on});
        let at = |p: Pos2| json!({"x": p.x, "y": p.y});
        let button = |p: Pos2, pressed: bool, m: Value| json!({"pointer_button": {"x": p.x, "y": p.y, "button": "Primary", "pressed": pressed, "modifiers": m}});
        // Shift goes down a frame before the press, as from the keyboard.
        frame(
            &mut f,
            json!([{"modifiers": shift(true)}, {"pointer_moved": at(from)}]),
        );
        frame(&mut f, json!([button(from, true, shift(true))]));
        for i in 1..=8 {
            let p = from.lerp(to, i as f32 / 8.0);
            frame(&mut f, json!([{"pointer_moved": at(p)}]));
        }
        frame(&mut f, json!([button(to, false, shift(true))]));
        frame(&mut f, json!([{"modifiers": shift(false)}]));
        frame(&mut f, json!([]));
        let mut picked = f.shots.app.canvas.selection.clone();
        picked.sort();
        assert_eq!(picked, vec![a, b], "both nodes are selected");
        // The event is checked like the others.
        let bad =
            f.handle(&json!({"frame": {"events": [{"modifiers": {"shift": 1}}]}}).to_string());
        assert!(reply(bad).0["error"].is_string());
    }

    #[test]
    fn right_clicking_a_groups_name_opens_the_group_menu() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = take(30) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        let app = &mut f.shots.app;
        app.picker.open = false;
        app.show_graph = true;
        app.core.set_mode(crate::Mode::Advanced);
        app.core.load_project(tir_project::Project::new("Masked"));
        // Noise wired into an Erosion grouped on its own (the land enters at its input), masked.
        let core = &mut app.core;
        let n = core.add_node("fractal_noise", [0.0, 0.0]).unwrap();
        let e = core.add_node("erosion", [260.0, 0.0]).unwrap();
        let pin = |node, pin| tir_core::PinRef { node, pin };
        let wire = tir_core::Wire {
            from: pin(n, 0),
            to: pin(e, 0),
        };
        core.apply(tir_core::Action::Connect { wire });
        let group = tir_core::groups::group_nodes(core.graph(), &core.registry, "Banks", &[e])
            .expect("the node groups");
        core.apply(group);
        let gid = *core.graph().groups.keys().next().expect("a group");
        let mask = tir_core::groups::mask_group(core.graph(), &core.registry, gid, None)
            .expect("the group masks");
        core.apply(mask);
        core.mark_saved();
        let v = cooked(&mut f);
        let groups = v["state"]["canvas"]["groups"].as_array().expect("groups");
        let title = groups
            .iter()
            .find(|g| g["name"] == "Banks")
            .map(|g| rect_of(&g["title"]))
            .unwrap_or_else(|| panic!("the group's title bar: {groups:?}"));
        // The group's name as drawn in its title bar, in pixels: where a person right-clicks.
        let ppp = f.shots.ppp;
        let name = f
            .shots
            .texts()
            .into_iter()
            .map(|(t, r, _)| (t, egui::Rect::from_min_max(r.min * ppp, r.max * ppp)))
            .find(|(t, r)| t == "Banks" && title.contains(r.center()))
            .map(|(_, r)| r.center())
            .expect("the name is drawn in the title bar");
        let press = |p: bool| json!([{"pointer_button": {"x": name.x, "y": name.y, "button": "Secondary", "pressed": p}}]);
        frame(
            &mut f,
            json!([{"pointer_moved": {"x": name.x, "y": name.y}}]),
        );
        frame(&mut f, press(true));
        frame(&mut f, press(false));
        frame(&mut f, json!([]));
        let texts: Vec<String> = f.shots.texts().into_iter().map(|(t, ..)| t).collect();
        assert!(
            texts.iter().any(|t| t == "Open group"),
            "the group menu opened"
        );
        assert!(
            texts.iter().any(|t| t == "Remove mask"),
            "a masked group's menu"
        );
        assert!(
            !texts.iter().any(|t| t == "Paste node"),
            "not the empty canvas's menu"
        );
    }

    #[test]
    fn a_ground_point_projects_into_the_view_and_unprojects_back() {
        let _one = crate::test_support::one_app_at_a_time();
        let Some(mut f) = take(30) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        f.shots.app.picker.open = false;
        let ask = |f: &mut Film, req: Value| reply(f.handle(&req.to_string())).0;
        let v = cooked(&mut f);
        assert!(
            f.shots.app.viewport.surface().is_some(),
            "the terrain was cooked"
        );
        let view = rect_of(&v["state"]["viewport"]["rect"]);
        let e = f.shots.app.core.project.meta.extent;
        let centre = [
            e.origin_m[0] + e.size_m[0] / 2.0,
            e.origin_m[1] + e.size_m[1] / 2.0,
        ];
        let far = [e.origin_m[0] - e.size_m[0] * 50.0, e.origin_m[1]];
        let p = ask(&mut f, json!({"project": [centre, far]}));
        let list = p["project"].as_array().expect("a list");
        assert_eq!(list.len(), 2);
        assert!(list[1].is_null(), "far off the map: {p}");
        let xy = list[0].as_array().expect("in view");
        let (x, y) = (xy[0].as_f64().unwrap(), xy[1].as_f64().unwrap());
        assert!(
            view.contains(Pos2::new(x as f32, y as f32)),
            "{xy:?} in {view:?}"
        );
        let u = ask(&mut f, json!({"unproject": [[x, y], [-10.0, -10.0]]}));
        let list = u["unproject"].as_array().expect("a list");
        assert!(list[1].is_null(), "off the view: {u}");
        let g = list[0].as_array().expect("on the terrain");
        // The first ground on the ray: the centre, or a hill in front of it a little way off.
        let tol = f64::from(e.size_m[0]) * 0.05;
        assert!(
            (g[0].as_f64().unwrap() - f64::from(centre[0])).abs() < tol,
            "{g:?}"
        );
        assert!(
            (g[1].as_f64().unwrap() - f64::from(centre[1])).abs() < tol,
            "{g:?}"
        );
        assert!(g[2].is_number(), "a height");
        // And that ground point is drawn at the pixel it came from.
        let back = ask(&mut f, json!({"project": [[g[0], g[1]]]}));
        let b = back["project"][0].as_array().expect("in view");
        let d = (b[0].as_f64().unwrap() - x).hypot(b[1].as_f64().unwrap() - y);
        assert!(d < 1.5, "{b:?} vs {xy:?}");
        for bad in [json!({"project": [[1]]}), json!({"unproject": "x"})] {
            assert!(ask(&mut f, bad.clone())["error"].is_string(), "{bad}");
        }
    }

    /// The autosave copies in `roots`, by name (hidden staging folders left out).
    fn copies(roots: &[PathBuf]) -> Vec<String> {
        let mut v: Vec<String> = roots
            .iter()
            .flat_map(|r| std::fs::read_dir(r).into_iter().flatten().flatten())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn quit_with_unsaved_changes_ends_at_once_and_writes_no_recovery_copy() {
        let _one = crate::test_support::one_app_at_a_time();
        let fps = 2;
        let Some(mut f) = take(fps) else {
            eprintln!("no wgpu adapter: skipping");
            return;
        };
        frame(&mut f, json!([]));
        f.shots.app.core.new_seeds_for_everything();
        assert!(f.shots.app.core.is_dirty());
        // Where a copy of this project goes (it is a Recipe, with a folder), and of an untitled one.
        let roots = [
            crate::recovery::copies_root(f.shots.app.core.project.dir.as_deref()),
            crate::recovery::copies_root(None),
        ];
        assert!(copies(&roots).is_empty(), "none yet");
        // The autosave runs on the film clock: past 60 film seconds a copy is written, in
        // far less wall time (frames without a grab are cheap).
        for _ in 0..(crate::recovery::AUTOSAVE_SECONDS as u32 * fps + 10) {
            frame(&mut f, json!([]));
        }
        let t0 = Instant::now();
        while copies(&roots).is_empty() && t0.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(50));
            frame(&mut f, json!([]));
        }
        f.shots.app.autosave.wait();
        let before = copies(&roots);
        assert_eq!(before.len(), 1, "one autosave copy after the long run");
        let asked = f.n;
        let lines = "{\"frame\": {}}
not json
{\"quit\": true}
{\"frame\": {}}
";
        let mut out = vec![];
        let t0 = Instant::now();
        serve(&mut f, lines.as_bytes(), &mut out).unwrap();
        assert!(t0.elapsed() < Duration::from_secs(10));
        let replies: Vec<Value> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(
            replies.len(),
            2,
            "a frame and an error, then nothing: {replies:?}"
        );
        assert_eq!(replies[0]["frame"], asked);
        assert!(
            replies[1]["error"].is_string(),
            "the good line after it still worked"
        );
        assert!(f.shots.app.confirm.is_none(), "no unsaved-changes question");
        assert_eq!(copies(&roots), before, "nothing written at quit");
        // A Close from the app ends the take too, after that frame's reply.
        f.shots.app.close_now = true;
        let mut out = vec![];
        serve(
            &mut f,
            "{\"frame\": {}}
{\"frame\": {}}
"
            .as_bytes(),
            &mut out,
        )
        .unwrap();
        let out = String::from_utf8(out).unwrap();
        assert_eq!(out.lines().count(), 1, "{out}");
        assert!(out.contains("\"Close\""), "{out}");
        assert_eq!(copies(&roots), before, "nothing written at Close");
        // The input's end ends it as well.
        serve(
            &mut f,
            "{\"frame\": {}}
"
            .as_bytes(),
            std::io::sink(),
        )
        .unwrap();
        assert_eq!(copies(&roots), before, "nothing written at the input's end");
        drop(f);
        assert_eq!(
            copies(&roots),
            before,
            "nothing written when the take is dropped"
        );
    }
}
