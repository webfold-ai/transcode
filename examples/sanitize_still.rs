//! Local file-pair entrypoint; no URL or network support.
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let first = args
        .next()
        .ok_or("usage: sanitize_still [--first-frame] INPUT OUTPUT")?;
    let first_frame = first == "--first-frame";
    let input = if first_frame {
        args.next().ok_or("missing input")?
    } else {
        first
    };
    let output = args.next().ok_or("usage: sanitize_still INPUT OUTPUT")?;
    if args.next().is_some() {
        return Err("unexpected argument".into());
    }
    if Path::new(&input) == Path::new(&output) {
        return Err("output must be a different file".into());
    }
    let mut data = Vec::new();
    fs::File::open(input)?
        .take(transcode::image_sanitize::MAX_INPUT_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    let (format, bytes) = if first_frame {
        transcode::image_sanitize::sanitize_first_frame(
            &data,
            transcode::image_sanitize::MAX_INPUT_BYTES,
        )?
    } else {
        transcode::image_sanitize::sanitize_still(
            &data,
            transcode::image_sanitize::MAX_INPUT_BYTES,
        )?
    };
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?
        .write_all(&bytes)?;
    println!("{}", format.mime());
    Ok(())
}
