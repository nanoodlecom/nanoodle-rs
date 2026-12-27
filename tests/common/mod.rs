//! For tests that run whole workflows.
#![allow(dead_code, unused_imports)] // Each test file uses its own part of this.

mod provider;

pub use provider::*;
use std::path::PathBuf;
use std::process::Command;

/// The command line program, unable to spend: it knows no key, and the
/// address it falls back to answers nothing. A test that forgets
/// `--base-url` must not reach NanoGPT with the developer's own key.
pub fn cli() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_nanoodle-rs"));
    command.env_remove("NANOGPT_API_KEY").env("NANOGPT_BASE_URL", "http://127.0.0.1:9");
    // A test run under `nohup` ignores hangups, and the program would too.
    // SAFETY: runs in the new process and only makes a system call.
    #[cfg(unix)]
    unsafe {
        std::os::unix::process::CommandExt::pre_exec(&mut command, || {
            libc::signal(libc::SIGHUP, libc::SIG_DFL);
            Ok(())
        });
    }
    command
}

pub fn on_path(name: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|folder| folder.join(name)).find(|file| file.is_file())
}

pub fn chromium() -> Option<PathBuf> {
    std::env::var_os("NANOODLE_CHROME").map(PathBuf::from).or_else(|| on_path("chromium"))
}

pub fn data_url(mime: &str, bytes: &[u8]) -> String {
    use base64::Engine;
    format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes))
}

/// A PNG of noise, which does not compress.
pub fn noise(width: u32, height: u32, alpha: u8) -> String {
    let mut seed = 1_u32;
    let mut rows = Vec::new();
    for at in 0..height * (width * 4 + 1) {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        rows.push(match at % (width * 4 + 1) { 0 => 0, at if at % 4 == 0 => alpha, _ => (seed >> 24) as u8 });
    }
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    std::io::Write::write_all(&mut packed, &rows).unwrap();
    let header = [&width.to_be_bytes()[..], &height.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in [(b"IHDR", header), (b"IDAT", packed.finish().unwrap()), (b"IEND", Vec::new())] {
        let mut crc = flate2::Crc::new();
        crc.update(kind);
        crc.update(&data);
        png.extend([&(data.len() as u32).to_be_bytes()[..], kind, &data, &crc.sum().to_be_bytes()].concat());
    }
    data_url("image/png", &png)
}
