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

/// Where the scan is: in code, a string, or a raw string closed by `"` and that many `#`.
#[derive(Clone, Copy, PartialEq)]
enum In {
    Code,
    Str,
    Raw(usize),
}

/// The character a `\u{…}` escape stands for; `chars` is just past the `u`.
fn unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars>) -> Option<char> {
    if chars.peek() != Some(&'{') {
        return None;
    }
    chars.next();
    let hex: String = chars.by_ref().take_while(|&h| h != '}').collect();
    u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32)
}

/// Every non-ASCII character inside a string or char literal in `src`, with its line. A
/// `\u{…}` escape counts as the character it stands for (it draws the same), and a string
/// that runs on over several lines is followed to its end.
fn literal_chars(src: &str) -> Vec<(char, usize)> {
    let mut out = vec![];
    let mut at = In::Code;
    for (n, line) in src.lines().enumerate() {
        if at == In::Code && line.trim_start().starts_with("//") {
            continue;
        }
        let mut chars = line.chars().peekable();
        let mut push = |c: char| {
            if !c.is_ascii() {
                out.push((c, n + 1));
            }
        };
        while let Some(c) = chars.next() {
            match at {
                In::Str => match c {
                    '\\' => {
                        if chars.next() == Some('u') {
                            unicode_escape(&mut chars).into_iter().for_each(&mut push);
                        }
                    }
                    '"' => at = In::Code,
                    _ => push(c),
                },
                In::Raw(hashes) => {
                    if c == '"'
                        && chars.clone().take(hashes).filter(|&h| h == '#').count() == hashes
                    {
                        for _ in 0..hashes {
                            chars.next();
                        }
                        at = In::Code;
                    } else {
                        push(c);
                    }
                }
                In::Code => match c {
                    '"' => at = In::Str,
                    'r' if matches!(chars.peek(), Some('#')) => {
                        let hashes = chars.clone().take_while(|&h| h == '#').count();
                        if chars.clone().nth(hashes) == Some('"') {
                            chars.nth(hashes);
                            at = In::Raw(hashes);
                        }
                    }
                    '\'' => {
                        // A char literal such as '▸' or '\u{25b8}'; a lifetime has no
                        // closing quote and is left alone.
                        let rest: Vec<char> = chars.clone().take(12).collect();
                        if rest.first() == Some(&'\\') && rest[1..].contains(&'\'') {
                            // The backslash, the escaped character, then on past the close.
                            chars.next();
                            if chars.next() == Some('u') {
                                unicode_escape(&mut chars).into_iter().for_each(&mut push);
                            }
                            for x in chars.by_ref() {
                                if x == '\'' {
                                    break;
                                }
                            }
                        } else if rest.get(1) == Some(&'\'') {
                            push(rest[0]);
                            chars.nth(1);
                        }
                    }
                    '/' if chars.peek() == Some(&'/') => break,
                    _ => {}
                },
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
    for c in ['✔', '✏', '−', '⬆', '⬇', '★', '×', '◀', '▶', '›'] {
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
    // This file's own samples hold undrawable characters on purpose.
    for path in files.into_iter().filter(|p| !p.ends_with("glyph_tests.rs")) {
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
    let src = "// \u{201C}x\u{201D}\nlet a = \"a \u{25B8} b\"; // \u{270E}\nlet c = '\u{25C9}';\n\
               let d = \"\\u{2744} and \\u{25b8} \\n\";\n\
               let e = \"runs on \\\n    \\u{2192} here\";\n\
               let q = ['\"', '\\'', '\\u{2190}'];\n\
               let r = r#\"say \"\u{2193}\"\"#; let s = \"\u{2191}\";\n";
    let found: Vec<(char, usize)> = literal_chars(src);
    assert_eq!(
        found,
        vec![
            ('\u{25B8}', 2),
            ('\u{25C9}', 3),
            ('\u{2744}', 4),
            ('\u{25B8}', 4),
            ('\u{2192}', 6),
            ('\u{2190}', 7),
            ('\u{2193}', 8),
            ('\u{2191}', 8),
        ]
    );
}
