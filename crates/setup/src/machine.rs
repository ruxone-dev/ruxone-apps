// SPDX-License-Identifier: GPL-2.0-or-later
//! What the helper does to the computer: files, programs, the firmware
//! socket. Behind a trait, so that the tests can stand in for all of it.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

pub struct Output {
    pub ok: bool,
    pub text: String,
}

pub trait Machine: Send + Sync {
    /// Where the files are: `/`, or a folder in tests.
    fn root(&self) -> &Path;
    /// Run a program with exactly these arguments; what it prints is returned.
    fn run(&self, program: &str, args: &[&str]) -> Output;
    /// Have the firmware for this USB product installed by the service that
    /// ruxone-us and ruxoned bring.
    fn firmware(&self, product: &str) -> bool;
    fn wait(&self, time: Duration);
}

pub struct System;

/// Every program is started by its full path, with this environment only.
const ENVIRONMENT: [(&str, &str); 3] = [
    ("PATH", "/usr/sbin:/usr/bin"),
    ("LC_ALL", "C.UTF-8"),
    ("HOME", "/root"),
];
const FIRMWARE_SOCKET: &str = "/run/ruxone-firmware.sock";
/// The service gives a download 150 s before it answers.
const FIRMWARE_LIMIT: Duration = Duration::from_secs(4 * 60);

impl Machine for System {
    fn root(&self) -> &Path {
        Path::new("/")
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        debug_assert!(program.starts_with('/'));
        eprintln!("ruxone-setup: {program} {}", args.join(" "));
        let output = Command::new(program)
            .args(args)
            .env_clear()
            .envs(ENVIRONMENT)
            .current_dir("/")
            .stdin(Stdio::null())
            .stderr(Stdio::inherit())
            .output();
        match output {
            Ok(o) => Output {
                ok: o.status.success(),
                text: String::from_utf8_lossy(&o.stdout).into_owned(),
            },
            Err(e) => {
                eprintln!("ruxone-setup: {program}: {e}");
                Output {
                    ok: false,
                    text: String::new(),
                }
            }
        }
    }

    fn firmware(&self, product: &str) -> bool {
        let ask = || -> std::io::Result<Vec<u8>> {
            let mut stream = UnixStream::connect(FIRMWARE_SOCKET)?;
            stream.set_read_timeout(Some(FIRMWARE_LIMIT))?;
            stream.write_all(format!("{product}\n").as_bytes())?;
            let mut answer = Vec::new();
            // Closed with the request unread, after the answer: that is fine.
            if let Err(e) = stream.take(64).read_to_end(&mut answer)
                && answer.is_empty()
            {
                return Err(e);
            }
            Ok(answer)
        };
        match ask() {
            Ok(answer) if answer.trim_ascii_end() == b"ok" => true,
            Ok(answer) => {
                let answer = String::from_utf8_lossy(&answer).into_owned();
                eprintln!(
                    "ruxone-setup: firmware for {product}: {}",
                    answer.trim_end()
                );
                false
            }
            Err(e) => {
                eprintln!("ruxone-setup: firmware for {product}: {e}");
                false
            }
        }
    }

    fn wait(&self, time: Duration) {
        std::thread::sleep(time);
    }
}

/// Written whole or not at all.
pub fn write(path: &Path, text: &str) -> std::io::Result<()> {
    let folder = path.parent().unwrap_or(Path::new("/"));
    fs::create_dir_all(folder)?;
    let mut new = PathBuf::from(path).into_os_string();
    new.push(".new");
    let mut file = fs::File::create(&new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    fs::rename(&new, path)?;
    fs::File::open(folder)?.sync_all()
}
