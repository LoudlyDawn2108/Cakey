mod config;
mod daemon;
mod telex;
mod tray;
mod vkbd;

use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use daemon::{Daemon, Signal, runtime_dir};
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM, SIGUSR1, SIGUSR2};

const USAGE: &str = "usage: cakey [run|toggle|vi|en|status]";

fn running_pid() -> Option<i32> {
    let pid: i32 = std::fs::read_to_string(runtime_dir().join("pid")).ok()?.trim().parse().ok()?;
    // make sure the pid was not reused by something else
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    String::from_utf8_lossy(&cmdline).contains("cakey").then_some(pid)
}

fn main() -> ExitCode {
    let cmd = std::env::args().nth(1).unwrap_or_else(|| "run".into());
    let _ = std::fs::create_dir_all(runtime_dir());

    let sig = match cmd.as_str() {
        "toggle" => Some(SIGUSR1),
        "vi" => Some(SIGUSR2),
        "en" => Some(SIGHUP),
        _ => None,
    };
    if let Some(sig) = sig {
        return match running_pid() {
            Some(pid) => {
                unsafe { libc::kill(pid, sig) };
                ExitCode::SUCCESS
            }
            None => {
                eprintln!("cakey is not running");
                ExitCode::FAILURE
            }
        };
    }
    match cmd.as_str() {
        "status" => {
            let s = running_pid()
                .and_then(|_| std::fs::read_to_string(runtime_dir().join("state")).ok())
                .map(|s| s.trim().to_owned())
                .unwrap_or_else(|| "OFF".into());
            println!("{s}");
            return ExitCode::SUCCESS;
        }
        "run" => {}
        "type" => {
            // debug: type the given text through the virtual keyboard
            let text = std::env::args().skip(2).collect::<Vec<_>>().join(" ");
            return match vkbd::VirtualKeyboard::connect().and_then(|mut vk| vk.send(None, 0, &text)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("{e}");
                    ExitCode::FAILURE
                }
            };
        }
        "-h" | "--help" | "help" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }

    if running_pid().is_some() {
        eprintln!("cakey is already running");
        return ExitCode::FAILURE;
    }
    let _ = std::fs::write(runtime_dir().join("pid"), std::process::id().to_string());
    // notify-send children are never waited for
    unsafe { libc::signal(libc::SIGCHLD, libc::SIG_IGN) };

    let mut signals = Vec::new();
    for (sigs, action) in [
        (&[SIGUSR1][..], Signal::Toggle),
        (&[SIGUSR2][..], Signal::Vi),
        (&[SIGHUP][..], Signal::En),
        (&[SIGTERM, SIGINT][..], Signal::Quit),
    ] {
        let (rx, tx) = UnixStream::pair().expect("socketpair");
        rx.set_nonblocking(true).ok();
        for &s in sigs {
            signal_hook::low_level::pipe::register(s, tx.try_clone().expect("dup"))
                .expect("signal handler");
        }
        signals.push((rx, action));
    }

    let code = match Daemon::new(config::load(), signals) {
        Ok(mut d) => {
            d.run();
            ExitCode::SUCCESS // dropping the devices releases the grabs
        }
        Err(e) => {
            eprintln!("[cakey] {e}");
            ExitCode::FAILURE
        }
    };
    let _ = std::fs::remove_file(runtime_dir().join("pid"));
    let _ = std::fs::remove_file(runtime_dir().join("state"));
    code
}
