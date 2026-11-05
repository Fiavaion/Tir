//! Text the app draws must be in egui's default fonts, or it shows as an empty box.

/// True when `c` draws as itself in egui's default proportional font, not as the empty-box
/// replacement. `Fonts::has_glyph` cannot tell: it reports false for any character that
/// happens to live in the same font as the box (the emoji font), so this compares the
/// glyph egui actually lays out with the one it lays out for a character no font has.
pub(crate) fn drawable(ctx: &egui::Context, c: char) -> bool {
    let font = egui::FontId::proportional(14.0);
    let uv = |s: char| {
        ctx.fonts_mut(|f| {
            let g = f.layout_no_wrap(s.to_string(), font.clone(), egui::Color32::WHITE);
            g.rows[0].row.glyphs[0].uv_rect
        })
    };
    uv(c) != uv('\u{10FFFD}')
}

#[test]
fn the_glyph_check_tells_drawn_characters_from_the_box() {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    for c in ['a', '—', '“', '😀'] {
        assert!(drawable(&ctx, c), "{c:?}");
    }
    assert!(!drawable(&ctx, '\u{E8FF}'));
}

/// Every non-ASCII character inside a string or char literal in `src`, with its line.
fn literal_chars(src: &str) -> Vec<(char, usize)> {
    let mut out = vec![];
    for (n, line) in src.lines().enumerate() {
        if line.trim_start().starts_with("//") {
            continue;
        }
        let mut in_str = false;
        let mut escaped = false;
        let mut chars = line.chars().peekable();
        while let Some(c) = chars.next() {
            if in_str {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '"' {
                    in_str = false;
                } else if !c.is_ascii() {
                    out.push((c, n + 1));
                }
            } else if c == '"' {
                in_str = true;
            } else if c == '\'' {
                // A char literal such as '▸' (lifetimes have no closing quote here).
                let rest: String = chars.clone().take(3).collect();
                let mut it = rest.chars();
                if let (Some(ch), Some('\'')) = (it.next(), it.next())
                    && !ch.is_ascii()
                {
                    out.push((ch, n + 1));
                }
            } else if c == '/' && chars.peek() == Some(&'/') {
                break;
            }
        }
    }
    out
}

/// Every `.rs` file under `dir`, in the module folders too.
fn rust_files(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![];
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(rust_files(&p));
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
    out
}

/// The symbols the group, slider and lesson controls draw as button text.
#[test]
fn the_check_edit_and_minus_symbols_are_in_the_default_fonts() {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    for c in ['✔', '✏', '−', '⬆', '⬇', '★', '×', '◀', '▶'] {
        assert!(drawable(&ctx, c), "{c:?} U+{:04X}", c as u32);
    }
}

/// Text the app draws must be in egui's default fonts, or it shows as an empty box.
#[test]
fn every_character_in_the_ui_strings_is_in_the_default_fonts() {
    let ctx = egui::Context::default();
    let mut out = ctx.run_ui(egui::RawInput::default(), |_| {});
    out.textures_delta.clear();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut missing = vec![];
    let mut files = rust_files(&dir);
    files.sort();
    assert!(files.len() > 10, "found the sources");
    for path in files {
        let src = std::fs::read_to_string(&path).unwrap();
        for (c, line) in literal_chars(&src) {
            if !drawable(&ctx, c) {
                let file = path.file_name().unwrap().to_string_lossy().into_owned();
                missing.push(format!("{file}:{line} {c:?} U+{:04X}", c as u32));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "not in the fonts:\n{}",
        missing.join("\n")
    );
}

#[test]
fn the_scan_finds_literal_characters_and_skips_comments() {
    // Escapes, so this file itself has no such characters for the scan to find.
    let src = "// \u{201C}x\u{201D}\nlet a = \"a \u{25B8} b\"; // \u{270E}\nlet c = '\u{25C9}';\n";
    let found: Vec<char> = literal_chars(src).into_iter().map(|(c, _)| c).collect();
    assert_eq!(found, vec!['\u{25B8}', '\u{25C9}']);
}
