use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write};
use std::path::Path;

use super::{clear_readonly_attribute, read_file_stamp, CachedAirportRecord, FileStamp};

const FLATTEN_LINE: &[u8] = b"1302 flatten 1";

struct AirportBlock {
    airport: CachedAirportRecord,
    start: u64,
    end: u64,
}

fn fields(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|byte| byte.is_ascii_whitespace())
        .filter(|field| !field.is_empty())
}

fn flatten_enabled(line: &[u8]) -> bool {
    fields(line).eq([b"1302".as_slice(), b"flatten", b"1"])
}

fn scan_blocks(mut reader: impl BufRead) -> io::Result<Vec<AirportBlock>> {
    let mut blocks = Vec::new();
    let mut current: Option<AirportBlock> = None;
    let mut raw = Vec::new();
    let mut position = 0;
    loop {
        raw.clear();
        let count = reader.read_until(b'\n', &mut raw)?;
        if count == 0 {
            break;
        }
        // Most apt.dat rows contain geometry. Decode text only for airport headers.
        let mut words = fields(&raw);
        match words.next() {
            Some(b"1" | b"16" | b"17") => {
                if let Some(mut previous) = current.take() {
                    previous.end = position;
                    blocks.push(previous);
                }
                if let Some(id) = words.nth(3) {
                    let icao = String::from_utf8_lossy(id).to_ascii_uppercase();
                    let name = words
                        .map(String::from_utf8_lossy)
                        .collect::<Vec<_>>()
                        .join(" ");
                    current = Some(AirportBlock {
                        airport: CachedAirportRecord {
                            airport_name: if name.is_empty() { icao.clone() } else { name },
                            icao,
                            flattened: false,
                            any_flattened: false,
                        },
                        start: position,
                        end: position,
                    });
                }
            }
            Some(b"1302") if words.eq([b"flatten".as_slice(), b"1"]) => {
                if let Some(block) = &mut current {
                    block.airport.flattened = true;
                    block.airport.any_flattened = true;
                }
            }
            _ => {}
        }
        position += count as u64;
    }
    if let Some(mut block) = current {
        block.end = position;
        blocks.push(block);
    }
    Ok(blocks)
}

fn summarize(blocks: Vec<AirportBlock>) -> Vec<CachedAirportRecord> {
    let mut airports = HashMap::<String, CachedAirportRecord>::new();
    for block in blocks {
        let airport = block.airport;
        airports
            .entry(airport.icao.clone())
            .and_modify(|entry| {
                entry.flattened &= airport.flattened;
                entry.any_flattened |= airport.any_flattened;
            })
            .or_insert(airport);
    }
    let mut records: Vec<_> = airports.into_values().collect();
    records.sort_by(|left, right| left.icao.cmp(&right.icao));
    records
}

pub(super) fn read_airports(path: &Path) -> io::Result<Vec<CachedAirportRecord>> {
    Ok(summarize(scan_blocks(BufReader::new(File::open(path)?))?))
}

fn write_block(mut writer: impl Write, block: &[u8], enabled: bool) -> io::Result<()> {
    let mut lines = block.split_inclusive(|byte| *byte == b'\n');
    if !enabled {
        for line in lines.filter(|line| !flatten_enabled(line)) {
            writer.write_all(line)?;
        }
        return Ok(());
    }

    let header = lines.next().unwrap_or_default();
    let mut position = header.len();
    let mut insert_at = position;
    for line in lines {
        position += line.len();
        if fields(line).next() == Some(b"1302") {
            insert_at = position;
        }
    }
    let (prefix, suffix) = block.split_at(insert_at);
    let eol = if prefix.ends_with(b"\r\n") || header.ends_with(b"\r\n") {
        b"\r\n".as_slice()
    } else {
        b"\n"
    };
    writer.write_all(prefix)?;
    if prefix.ends_with(b"\n") {
        writer.write_all(FLATTEN_LINE)?;
        writer.write_all(eol)?;
    } else {
        writer.write_all(eol)?;
        writer.write_all(FLATTEN_LINE)?;
    }
    writer.write_all(suffix)
}

pub(super) struct FileUpdate {
    pub airports: Vec<CachedAirportRecord>,
    pub changed: HashSet<String>,
    pub stamp: FileStamp,
}

fn backup_if_needed(source: &mut File, directory: &Path) -> io::Result<()> {
    let backup = directory.join("apt.dat.xfast.bak");
    if backup.is_file() {
        return Ok(());
    }
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    source.rewind()?;
    io::copy(source, temporary.as_file_mut())?;
    temporary
        .as_file()
        .set_permissions(source.metadata()?.permissions())?;
    temporary.as_file().sync_all()?;
    match temporary.persist_noclobber(&backup) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists && backup.is_file() => {
            Ok(())
        }
        Err(error) => Err(error.error),
    }
}

pub(super) fn apply(path: &Path, desired: &HashMap<String, bool>) -> io::Result<FileUpdate> {
    let original_stamp = read_file_stamp(path)?;
    let mut source = File::open(path)?;
    let mut blocks = scan_blocks(BufReader::new(&source))?;
    let mut edits = blocks
        .iter_mut()
        .filter_map(|block| {
            let &enabled = desired.get(&block.airport.icao)?;
            (enabled != block.airport.flattened).then_some((block, enabled))
        })
        .peekable();
    let mut changed = HashSet::new();
    if edits.peek().is_some() {
        // All byte ranges come from this open file. Each source is replaced only once,
        // including when many saved overrides or multiple blocks share the same file.
        source.rewind()?;
        let directory = path.parent().ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "apt.dat has no parent directory")
        })?;
        let mut temp = tempfile::NamedTempFile::new_in(directory)?;
        let mut position = 0;
        let mut original = Vec::new();
        let mut writer = BufWriter::new(temp.as_file_mut());
        for (block, enabled) in edits {
            let copy_len = block.start - position;
            if io::copy(&mut (&mut source).take(copy_len), &mut writer)? != copy_len {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "apt.dat changed during the edit",
                ));
            }
            original.resize((block.end - block.start) as usize, 0);
            source.read_exact(&mut original)?;
            write_block(&mut writer, &original, enabled)?;
            block.airport.flattened = enabled;
            block.airport.any_flattened = enabled;
            changed.insert(block.airport.icao.clone());
            position = block.end;
        }
        io::copy(&mut source, &mut writer)?;
        writer.flush()?;
        drop(writer);
        temp.as_file()
            .set_permissions(source.metadata()?.permissions())?;
        temp.as_file().sync_all()?;
        backup_if_needed(&mut source, directory)?;
        if read_file_stamp(path)? != original_stamp {
            return Err(io::Error::other(
                "apt.dat changed during the edit. Refresh and try again.",
            ));
        }
        drop(source);
        clear_readonly_attribute(path)?;
        temp.persist(path).map_err(|error| error.error)?;
    } else if read_file_stamp(path)? != original_stamp {
        return Err(io::Error::other(
            "apt.dat changed during the edit. Refresh and try again.",
        ));
    }
    Ok(FileUpdate {
        airports: summarize(blocks),
        changed,
        stamp: read_file_stamp(path)?,
    })
}
