//! Fixed no-network binary bridge for a local branding sanitizer.
//!
//! One bounded binary image on stdin; success is a same-format, re-encoded
//! still image on stdout. Errors do not emit image bytes or input details.
//! External caller owns deadline, process isolation, memory/concurrency limits.
use std::{
    io::{self, Read, Write},
    process::ExitCode,
};
use transcode::image_sanitize::{sanitize_first_frame, MAX_INPUT_BYTES};

const AVATAR_BYTES: usize = 512 * 1024;
const MAX_OUTPUT_BYTES: usize = 2 * 1024 * 1024;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let cap = match args
        .next()
        .and_then(|arg| arg.into_string().ok())
        .as_deref()
    {
        Some("logo") => MAX_INPUT_BYTES,
        Some("avatar") => AVATAR_BYTES,
        _ => return ExitCode::from(64),
    };
    if args.next().is_some() {
        return ExitCode::from(64);
    }
    let mut input = Vec::new();
    if io::stdin()
        .lock()
        .take(cap as u64 + 1)
        .read_to_end(&mut input)
        .is_err()
    {
        return ExitCode::FAILURE;
    }
    let Ok((_, output)) = sanitize_first_frame(&input, cap) else {
        return ExitCode::from(2);
    };
    if output.is_empty() || output.len() > MAX_OUTPUT_BYTES {
        return ExitCode::from(2);
    }
    // The only successful output is the complete constructed image. Caller must
    // check exit status, declared size and same input/output format before use.
    if io::stdout().lock().write_all(&output).is_err() {
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
