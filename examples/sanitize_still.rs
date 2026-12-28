//! Local file-pair entrypoint; no URL or network support.
use std::{
    fs,
    io::{Read, Write},
    path::Path,
};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let input = args.next().ok_or("usage: sanitize_still INPUT OUTPUT")?;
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
    let (format, bytes) = transcode::image_sanitize::sanitize_still(
        &data,
        transcode::image_sanitize::MAX_INPUT_BYTES,
    )?;
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)?
        .write_all(&bytes)?;
    println!("{}", format.mime());
    Ok(())
}
