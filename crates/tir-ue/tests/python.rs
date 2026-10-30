//! `tir_import.py`'s material logic (instance overrides, switching back to the simple material,
//! half-built bases, instance names) against a stub `unreal` module, under plain python3.

#[test]
fn tir_import_with_a_stub_editor() {
    let d = tempfile::tempdir().unwrap();
    tir_ue::write_python_fallback(d.path()).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/tir_import_stub.py");
    let run = "import runpy, sys; sys.argv = sys.argv[1:]; runpy.run_path(sys.argv[0], run_name='__main__')";
    if let Some(out) =
        tir_ue::testing::run_python(run, &[std::ffi::OsStr::new(script), d.path().as_os_str()])
    {
        assert!(out.trim_end().ends_with("ok"), "{out}");
    }
}
