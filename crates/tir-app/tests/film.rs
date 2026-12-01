//! The film hook end to end (fix request T-001): the real `tir-app --film` in a temp Tír
//! folder on Rolling Hills, driven over its pipes as FiavaionTuts' driver does. The Hill
//! height slider is found in `a11y` and dragged, the cook waited for, 30 frames grabbed, and
//! the frames before and after the drag differ; the Erosion node's Bypass flag is clicked
//! where `state.canvas` says it is and toggles; the middle of the map projects into the
//! viewport; `quit` exits 0. Every event shape is sent at least once.
//!
//! `cargo test -p tir-app --features film --test film`. Skips without a hardware graphics
//! adapter, unless `TIR_REQUIRE_GPU` is set (then it fails).
#![cfg(feature = "film")]

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const W: usize = 2560;
const H: usize = 1440;

fn require_gpu() -> bool {
    std::env::var_os("TIR_REQUIRE_GPU").is_some_and(|v| !v.is_empty() && v != "0")
}

struct Take {
    child: Child,
    stdin: ChildStdin,
    out: BufReader<ChildStdout>,
    err: Arc<Mutex<String>>,
}

impl Take {
    fn send(&mut self, v: Value) {
        writeln!(self.stdin, "{v}").expect("the hook reads");
        self.stdin.flush().expect("the hook reads");
    }

    fn line(&mut self) -> Option<Value> {
        let mut l = String::new();
        let n = self.out.read_line(&mut l).expect("the hook writes");
        (n > 0).then(|| serde_json::from_str(&l).unwrap_or_else(|e| panic!("{e}: {l}")))
    }

    fn reply(&mut self) -> Value {
        match self.line() {
            Some(v) => v,
            None => panic!("the hook ended early:\n{}", self.err.lock().unwrap()),
        }
    }

    /// One frame with `events`; its reply, and its pixels when grabbed.
    fn frame(&mut self, events: Value, grab: bool) -> (Value, Option<Vec<u8>>) {
        self.send(json!({"frame": {"events": events, "grab": grab}}));
        let v = self.reply();
        assert!(v.get("error").is_none(), "{v}");
        let pixels = grab.then(|| {
            let mut p = vec![0u8; W * H * 4];
            self.out.read_exact(&mut p).expect("the frame's pixels");
            p
        });
        (v, pixels)
    }

    fn idle(&mut self) -> Value {
        self.frame(json!([]), false).0
    }

    /// Frames a little apart (the cook runs on the wall clock) until the cook has caught up,
    /// at most `secs` seconds; then a few more for the view drawn on workers.
    fn settle(&mut self, secs: u64) -> Value {
        let t0 = Instant::now();
        loop {
            let v = self.idle();
            if v["state"]["cook"]["busy"] == false || t0.elapsed().as_secs() >= secs {
                assert!(v["state"]["cook"]["busy"] == false, "the cook caught up");
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        for _ in 0..15 {
            std::thread::sleep(Duration::from_millis(20));
            self.idle();
        }
        self.idle()
    }

    /// A left click at `p` (physical pixels).
    fn click(&mut self, p: [f32; 2]) {
        let at = json!({"x": p[0], "y": p[1]});
        let press = |pressed: bool| {
            json!([{"pointer_button": {"x": p[0], "y": p[1], "button": "Primary", "pressed": pressed,
                "modifiers": {"alt": false, "ctrl": false, "shift": false, "mac_cmd": false, "command": false}}}])
        };
        self.frame(json!([{"pointer_moved": at}]), false);
        self.frame(press(true), false);
        self.frame(press(false), false);
        self.idle();
    }
}

fn rect(v: &Value) -> [f32; 4] {
    let a = v.as_array().unwrap_or_else(|| panic!("a rect: {v}"));
    assert_eq!(a.len(), 4, "{v}");
    std::array::from_fn(|i| a[i].as_f64().expect("a number") as f32)
}

fn centre(r: [f32; 4]) -> [f32; 2] {
    [(r[0] + r[2]) / 2.0, (r[1] + r[3]) / 2.0]
}

fn a11y<'a>(v: &'a Value, role: &str, name: &str) -> Option<&'a Value> {
    v["a11y"]
        .as_array()?
        .iter()
        .find(|n| n["role"] == role && n["name"] == name && !n["rect"].is_null())
}

#[test]
fn a_take_drags_a_slider_toggles_a_flag_aims_the_camera_and_quits() {
    let home = tempfile::tempdir().unwrap();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_tir-app"));
    cmd.arg("--film")
        .env("TIR_HOME", home.path())
        .env("TIR_RECIPE", "rolling-hills")
        .env("TIR_FILM_SIZE", format!("{W}x{H}"))
        .env("TIR_FILM_SCALE", "1.5")
        .env("TIR_FILM_FPS", "30")
        .env("TIR_FILM_THEME", "dark")
        .env_remove("TIR_MODE")
        .env_remove("TIR_START")
        .env_remove("TIR_ASSISTANT")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("tir-app starts");
    let err = Arc::new(Mutex::new(String::new()));
    let mut stderr = child.stderr.take().unwrap();
    let sink = err.clone();
    let drain = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s);
        sink.lock().unwrap().push_str(&s);
    });
    let mut t = Take {
        stdin: child.stdin.take().unwrap(),
        out: BufReader::new(child.stdout.take().unwrap()),
        child,
        err,
    };

    // The hello, or no hardware adapter (exit 3 before it).
    let Some(hello) = t.line() else {
        let status = t.child.wait().unwrap();
        drain.join().unwrap();
        let err = t.err.lock().unwrap().clone();
        let no_gpu = status.code() == Some(3) && err.contains("graphics");
        assert!(
            no_gpu && !require_gpu(),
            "the hook ended before its hello ({status}):\n{err}"
        );
        eprintln!("no hardware graphics adapter: skipping the film smoke test");
        return;
    };
    assert_eq!(hello["hello"], "tir-film");
    assert_eq!(hello["protocol"], 1);
    assert_eq!(hello["size"], json!([W, H]));

    // Every event shape the driver sends (pointer_button below, in the drag).
    let first = t.idle();
    assert_eq!(first["frame"], 0);
    let view = rect(&first["state"]["viewport"]["rect"]);
    let mid = centre(view);
    let mods =
        json!({"alt": false, "ctrl": false, "shift": false, "mac_cmd": false, "command": false});
    t.frame(
        json!([
            {"pointer_moved": {"x": mid[0], "y": mid[1]}},
            {"wheel": {"dx": 0, "dy": 1, "unit": "Line", "modifiers": mods}},
            {"mouse_moved": {"dx": 3, "dy": 0}},
            {"key": {"key": "Escape", "pressed": true, "modifiers": mods}},
            {"key": {"key": "Escape", "pressed": false, "modifiers": mods}},
            {"text": {"text": "x"}},
            {"paste": {"text": "y"}},
        ]),
        false,
    );

    // The Hill height slider, dragged.
    let v = t.settle(240);
    assert_eq!(
        v["state"]["view"], "simple",
        "Rolling Hills opens on the Simple view"
    );
    let slider = a11y(&v, "Slider", "Hill height")
        .unwrap_or_else(|| panic!("no Hill height slider in a11y"))
        .clone();
    let (_, before) = t.frame(json!([]), true);
    let before = before.unwrap();
    let r = rect(&slider["rect"]);
    let [x, y] = centre(r);
    let button = |x: f32, pressed: bool| json!([{"pointer_button": {"x": x, "y": y, "button": "Primary", "pressed": pressed, "modifiers": mods}}]);
    t.frame(json!([{"pointer_moved": {"x": x, "y": y}}]), false);
    t.frame(button(x, true), false);
    let to = x + (r[2] - r[0]) * 0.4;
    for i in 1..=8 {
        let px = x + (to - x) * i as f32 / 8.0;
        t.frame(json!([{"pointer_moved": {"x": px, "y": y}}]), false);
    }
    t.frame(button(to, false), false);
    t.settle(240);
    let mut last = None;
    let mut after = Value::Null;
    for _ in 0..30 {
        let (v, p) = t.frame(json!([]), true);
        assert_eq!(p.as_ref().map(Vec::len), Some(W * H * 4));
        last = p;
        after = v;
    }
    let moved = a11y(&after, "Slider", "Hill height").expect("still there");
    assert_ne!(moved["value"], slider["value"], "the slider moved");
    let last = last.unwrap();
    let differ = before
        .chunks(4)
        .zip(last.chunks(4))
        .filter(|(a, b)| a != b)
        .count();
    assert!(
        differ > W * H / 100,
        "the frames before and after the drag differ ({differ} pixels)"
    );

    // The graph view: the Erosion node's Bypass flag, clicked where the canvas says it is.
    let how = a11y(&after, "Button", "How is this made?")
        .unwrap_or_else(|| panic!("no How is this made? button"))
        .clone();
    t.click(centre(rect(&how["rect"])));
    for _ in 0..20 {
        t.idle();
    }
    let v = t.settle(240);
    assert_eq!(v["state"]["view"], "graph");
    let erosion = |v: &Value| {
        v["state"]["canvas"]["nodes"]
            .as_array()
            .and_then(|n| {
                n.iter()
                    .find(|n| n["type"].as_str().is_some_and(|t| t.contains("erosion")))
            })
            .cloned()
            .unwrap_or_else(|| panic!("no Erosion node on the canvas: {}", v["state"]["canvas"]))
    };
    let node = erosion(&v);
    let bypassed = node["flags"]["bypass"].as_bool().unwrap();
    t.click(centre(rect(&node["parts"]["bypass"])));
    let v = t.idle();
    assert_eq!(
        erosion(&v)["flags"]["bypass"],
        json!(!bypassed),
        "the Bypass flag toggled"
    );
    // Its View flag (the eye) shows it on one click and stops on the next (T-016).
    for want in [true, false] {
        let eye = centre(rect(&erosion(&v)["parts"]["view"]));
        t.click(eye);
        let v = t.idle();
        assert_eq!(
            erosion(&v)["flags"]["view"],
            json!(want),
            "a click on the View flag set it {want}"
        );
    }

    // The middle of the map is drawn inside the viewport.
    let v = t.settle(240);
    let e = &v["state"]["extent"];
    let m = |k: &str, i: usize| e[k][i].as_f64().unwrap();
    let ground = [
        m("origin_m", 0) + m("size_m", 0) / 2.0,
        m("origin_m", 1) + m("size_m", 1) / 2.0,
    ];
    t.send(json!({"project": [ground]}));
    let p = t.reply();
    let xy = p["project"][0]
        .as_array()
        .unwrap_or_else(|| panic!("the middle is in view: {p}"));
    let (x, y) = (
        xy[0].as_f64().unwrap() as f32,
        xy[1].as_f64().unwrap() as f32,
    );
    let view = rect(&v["state"]["viewport"]["rect"]);
    assert!(
        (view[0]..=view[2]).contains(&x) && (view[1]..=view[3]).contains(&y),
        "{xy:?} in {view:?}"
    );

    // Quit: no reply, exit 0 at once.
    t.send(json!({"quit": true}));
    let t0 = Instant::now();
    let status = loop {
        if let Some(s) = t.child.try_wait().unwrap() {
            break s;
        }
        assert!(
            t0.elapsed() < Duration::from_secs(30),
            "the take did not end"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(t.line().is_none(), "nothing after quit");
    drain.join().unwrap();
    assert_eq!(status.code(), Some(0), "{}", t.err.lock().unwrap());
}
