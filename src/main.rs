#[cfg(target_os = "macos")]
mod desktop;
use anyhow::{Result, bail};
use std::{sync::atomic::AtomicBool, time::Instant};
use supermail::{app::App, gmail::auth, paths, snapshot, surface};

fn main() -> Result<()> {
    let start = Instant::now();
    let arg = std::env::args().nth(1);
    let cmd = arg.as_deref().unwrap_or("");
    match cmd {
        "--serve-demo" => {
            return surface::serve(
                std::env::args()
                    .nth(2)
                    .map(|s| s.parse())
                    .transpose()?
                    .unwrap_or(4180),
                std::env::args()
                    .nth(3)
                    .map(|s| s.parse())
                    .transpose()?
                    .unwrap_or(0),
            );
        }
        "--help" | "-h" => {
            println!(
                "Supermail [--calendar | --import-calendar | --serve-demo [PORT [ADDITIONAL_ROWS]] | --smoke | --connect | --sync-readonly | --verify-cache | --cache-smoke | --import-readonly]"
            );
            return Ok(());
        }
        "--smoke" => {
            #[cfg(target_os = "macos")]
            return desktop::launch(App::start(None, true)?, surface::Check::Demo, start);
        }
        _ => {}
    }
    let root = paths::root()?;
    let _lock = paths::lock(&root)?;
    match cmd {
        "--import-calendar" => snapshot::import_calendar(&root, std::io::stdin().lock()),
        "--import-readonly" => snapshot::import(&root, std::io::stdin().lock()),
        "--verify-cache" => snapshot::verify(&root),
        "--sync-readonly" => snapshot::sync_readonly(&root),
        #[cfg(target_os = "macos")]
        "--cache-smoke" => desktop::launch(App::cache_check(&root)?, surface::Check::Cache, start),
        "--connect" => {
            let hint = paths::read_account(&root)?;
            let a = auth::authorize(&root, None, hint.as_ref(), &AtomicBool::new(false))?;
            paths::select_account(&root, &a)?;
            println!("Gmail authorized. Refresh grant saved in macOS Keychain.");
            Ok(())
        }
        #[cfg(target_os = "macos")]
        "" | "--calendar" => {
            desktop::launch(App::start(Some(root), false)?, surface::Check::None, start)
        }
        _ => bail!("Use --help for available options. The desktop window requires macOS."),
    }
}
