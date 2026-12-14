//! QBX command-line entry point.
//!
//! Usage:
//!   qbx run  <file.bas>            Run a BASIC program
//!   qbx build <file.bas> [-o out]  Produce a standalone executable
//!   qbx check <file.bas>           Parse and type-check only
//!   qbx --version
//!
//! If the binary was produced by `qbx build`, the embedded payload runs
//! automatically (no subcommand needed).

use qbx::{ast, builder, gui_runtime, interpreter, parser};
use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    // If we are a packaged executable, run the embedded source immediately.
    if let Some(src) = builder::embedded_payload() {
        return run_source(&src, "<embedded>", true);
    }

    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("QBX {}\n", env!("CARGO_PKG_VERSION"));
        eprintln!("Usage:");
        eprintln!("  qbx run <file.bas>              Run a BASIC program");
        eprintln!("  qbx build <file.bas> [-o out]   Build a standalone executable");
        eprintln!("  qbx check <file.bas>            Parse and type-check only");
        eprintln!("  qbx --version");
        return ExitCode::from(1);
    }
    match args[1].as_str() {
        "--version" | "-v" => { println!("QBX {}", env!("CARGO_PKG_VERSION")); ExitCode::from(0) }
        "run" => {
            if args.len() < 3 { eprintln!("usage: qbx run <file.bas>"); return ExitCode::from(1); }
            let path = &args[2];
            let src = match std::fs::read_to_string(path) {
                Ok(s) => s,
                Err(e) => { eprintln!("Cannot read {}: {}", path, e); return ExitCode::from(1); }
            };
            run_source(&src, path, false)
        }
        "check" => {
            if args.len() < 3 { eprintln!("usage: qbx check <file.bas>"); return ExitCode::from(1); }
            let path = &args[2];
            let src = std::fs::read_to_string(path).unwrap_or_default();
            match parser::Parser::parse_file(path, &src) {
                Ok(_) => { println!("OK: {} parsed successfully", path); ExitCode::from(0) }
                Err(e) => { eprintln!("{}: {}", path, e); ExitCode::from(1) }
            }
        }
        "build" => {
            if args.len() < 3 { eprintln!("usage: qbx build <file.bas> [-o out]"); return ExitCode::from(1); }
            let path = PathBuf::from(&args[2]);
            let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "app".into());
            let out: PathBuf = if args.len() >= 5 && args[3] == "-o" { PathBuf::from(&args[4]) }
                else if cfg!(windows) { PathBuf::from(format!("{}.exe", stem)) }
                else { PathBuf::from(stem.clone()) };
            // First verify it parses.
            let src = match std::fs::read_to_string(&path) { Ok(s) => s, Err(e) => { eprintln!("Cannot read {}: {}", path.display(), e); return ExitCode::from(1); } };
            if let Err(e) = parser::Parser::parse_file(path.to_str().unwrap_or("<file>"), &src) {
                eprintln!("{}: {}", path.display(), e);
                return ExitCode::from(1);
            }
            match builder::build_executable(&path, &out) {
                Ok(p) => { println!("Built: {}", p.display()); ExitCode::from(0) }
                Err(e) => { eprintln!("Build failed: {}", e); ExitCode::from(1) }
            }
        }
        other => { eprintln!("unknown command: {}", other); ExitCode::from(1) }
    }
}

fn run_source(src: &str, filename: &str, is_embedded: bool) -> ExitCode {
    let module = match parser::Parser::parse_file(filename, src) {
        Ok(m) => m,
        Err(e) => { eprintln!("{}: {}", filename, e); return ExitCode::from(1); }
    };
    let mut it = interpreter::Interpreter::new(filename).with_stdout();
    if let Err(e) = it.run(&module) {
        eprintln!("{}: {}", filename, e);
        return ExitCode::from(1);
    }
    // If the program declares GUI windows, launch the GUI runtime.
    let _ = is_embedded;
    if !it.windows.is_empty() {
        let windows: Vec<ast::GuiNode> = it.windows.iter().map(|w| w.node.clone()).collect();
        launch_gui(it, windows);
        return ExitCode::from(0);
    }
    ExitCode::from(0)
}

fn launch_gui(it: interpreter::Interpreter, windows: Vec<ast::GuiNode>) {
    // Wrap the interpreter in an Rc<RefCell<>> for the egui app.
    let interp = std::rc::Rc::new(std::cell::RefCell::new(it));
    let app = gui_runtime::QbxApp::new(interp.clone(), windows);
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([800.0, 600.0])
            .with_title("QBX Application"),
        ..Default::default()
    };
    let result = eframe::run_native("QBX", opts, Box::new(|_cc| Box::new(app)));
    if let Err(e) = result {
        eprintln!("GUI error: {:?}", e);
    }
}
