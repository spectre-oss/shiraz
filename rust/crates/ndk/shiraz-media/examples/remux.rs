// SPDX-License-Identifier: GPL-3.0-only
//! Inspect an unfragmented MP4 or WAV, optionally copy the samples to a new file.
//! Run with cargo run -p shiraz-media --example remux -- input.mp4 [output.mp4]
use shiraz_media::{
    Error,
    extractor::Extractor,
    format::BufferInfo,
    mp4::{Muxer, OutputFormat},
};
use std::{env, fs::File};

fn main() -> Result<(), Error> {
    let mut args = env::args_os().skip(1);
    let mut reader = Extractor::open(args.next().ok_or(Error::Invalid)?)?;
    println!("{}", reader.file_format());
    let mut output = if let Some(path) = args.next() {
        Some(Muxer::new(File::create_new(path)?, OutputFormat::Mp4))
    } else {
        None
    };
    for i in 0..reader.track_count() {
        let format = reader.track_format(i)?;
        println!("track {i} {format}");
        if let Some(writer) = &mut output {
            writer.add_track(format)?;
            if let Some(degrees) = format.i32("rotation-degrees") {
                writer.set_orientation(degrees as u16)?;
            }
        }
        reader.select_track(i, true)?;
    }
    if let Some(writer) = &mut output {
        writer.start()?;
    }
    let mut buffer = Vec::new();
    let mut count = 0;
    while let Some(sample) = reader.sample() {
        if sample.size > 64 * 1024 * 1024 {
            return Err(Error::TooLarge);
        }
        buffer.resize(sample.size, 0);
        reader.read_sample(&mut buffer)?;
        if let Some(writer) = &mut output {
            writer.write_sample_at_dts(
                sample.track,
                &buffer,
                BufferInfo {
                    offset: 0,
                    size: sample.size,
                    time_us: sample.time_us,
                    flags: sample.flags,
                },
                sample.decode_time_us,
            )?;
        }
        count += 1;
        reader.advance();
    }
    if let Some(writer) = output {
        writer.finish()?;
    }
    println!("{count} samples");
    Ok(())
}
