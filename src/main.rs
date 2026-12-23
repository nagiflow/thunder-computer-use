//! thunder-computer-use: fast, background computer use for AI agents (macOS).

#[cfg(target_os = "macos")]
mod browser;
#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
mod mcp;
#[cfg(target_os = "macos")]
mod repl;
mod tree;

const USAGE: &str = "thunder-cu — background computer use for AI agents

Usage:
  thunder-cu [mcp]        Run the MCP server on stdio (default)
  thunder-cu run <js>     Run JavaScript against the cua API once and print the output
  thunder-cu doctor       Check permissions and platform support
  thunder-cu install-browser [extension-id...]
                          Register the Chrome/Brave/Edge/Arc bridge for the Thunder extension
  thunder-cu --version";

#[cfg(target_os = "macos")]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Chrome starts native messaging hosts with the extension origin as argument.
    if args.first().is_some_and(|a| a.starts_with("chrome-extension://")) {
        browser::host::run();
    }
    match args.first().map(String::as_str) {
        None | Some("mcp") => mcp::serve(),
        Some("install-browser") => install_browser(&args[1..]),
        Some("run") => run(args[1..].join(" ")),
        Some("doctor") => doctor(),
        Some("-V" | "--version" | "version") => {
            println!("thunder-cu {}", env!("CARGO_PKG_VERSION"))
        }
        _ => println!("{USAGE}"),
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("thunder-cu currently supports macOS only. Windows and Linux backends are planned.");
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
fn run(code: String) -> ! {
    mac::cursor::run_main_loop(move || {
        let mut r = repl::Repl::new(Default::default());
        let t = std::time::Instant::now();
        let out = r.run(&code);
        for (i, it) in out.items.iter().skip(1).enumerate() {
            match it {
                repl::Item::Text(t) => println!("{t}"),
                repl::Item::Image { data, .. } => {
                    let p = std::env::temp_dir().join(format!("thunder-shot-{i}.jpg"));
                    let _ = std::fs::write(&p, data);
                    println!("[image {} bytes -> {}]", data.len(), p.display());
                }
            }
        }
        eprintln!("-- {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
        // Let the cursor fade before exiting.
        std::thread::sleep(std::time::Duration::from_millis(1500));
        std::process::exit(if out.is_error { 1 } else { 0 });
    })
}

#[cfg(target_os = "macos")]
fn doctor() {
    use mac::cf::{SKYLIGHT, dlsym};
    let (ax, screen) = mac::desktop::permissions();
    let ok = |b: bool| if b { "ok" } else { "MISSING" };
    println!("thunder-cu {}", env!("CARGO_PKG_VERSION"));
    println!("Accessibility permission:   {}", ok(ax));
    println!("Screen Recording permission: {} (only needed for screenshots)", ok(screen));
    for (lib, sym) in [
        (None, "_AXUIElementGetWindow"),
        (None, "CGEventSetWindowLocation"),
        (Some(SKYLIGHT), "SLEventPostToPid"),
        (Some(SKYLIGHT), "SLPSPostEventRecordTo"),
        (Some(SKYLIGHT), "_SLPSSetFrontProcessWithOptions"),
    ] {
        println!("{sym:32} {}", ok(!dlsym(lib, sym).is_null()));
    }
    if !ax {
        mac::desktop::request_accessibility();
        println!(
            "\nGrant Accessibility to the app that runs thunder-cu (your terminal or MCP client):\nSystem Settings > Privacy & Security > Accessibility. Then restart that app."
        );
    }
}

/// Extensions allowed to start the bridge.
#[cfg(target_os = "macos")]
const EXTENSION_IDS: [&str; 2] = [
    "oljicfpdpoelllgjbcckcijigfaagaap", // Chrome Web Store
    "jlhgokpighkmkakmffgiabajgaafgelc", // unpacked `extension/` (fixed by the manifest key)
];

#[cfg(target_os = "macos")]
fn install_browser(extra: &[String]) {
    let mut ids: Vec<String> = EXTENSION_IDS.map(String::from).to_vec();
    ids.extend(extra.iter().cloned());
    match browser::host::install(&ids) {
        Ok(paths) if paths.is_empty() => {
            eprintln!("No Chromium-family browser profile folder found (Chrome, Brave, Edge, Arc, Vivaldi, Chromium).")
        }
        Ok(paths) => {
            for p in paths {
                println!("registered {}", p.display());
            }
            println!(
                "\nNow load the extension: open chrome://extensions, enable Developer mode, click \"Load unpacked\" and pick the `extension` folder of thunder-computer-use. Then restart the browser once."
            );
        }
        Err(e) => {
            eprintln!("install failed: {e}");
            std::process::exit(1);
        }
    }
}
