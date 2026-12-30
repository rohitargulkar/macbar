//! App icons as Macbar draws them, kept in a file next to the settings. Making one asks
//! Windows' shell for it, which is slow and leaves the shell's own large pictures in memory
//! (see `icon_helper`); reading them back here is neither.
//!
//! The file: `MAGIC`, how many sizes each icon has and which, then for each icon its key's
//! length, its key, and its picture at each size as premultiplied RGBA. Numbers are
//! little-endian u32s.

use std::collections::HashMap;
use std::io::{Read, Seek};
use std::path::{Path, PathBuf};
use std::time::Duration;

use tiny_skia::{IntSize, Pixmap};

const MAGIC: &[u8; 4] = b"MBI1";
/// The most a size can be, so that a broken file can't ask for gigabytes.
const LARGEST: u32 = 1024;

/// The icons by key, each at every size asked for, in that order.
pub type Icons = HashMap<String, Vec<Pixmap>>;

/// The file the icons called `name` are in.
fn path(name: &str) -> Option<PathBuf> {
    // Beside the settings, so that uninstalling takes it along.
    let settings = crate::settings::path()?;
    Some(settings.with_file_name(format!("icons-{name}.bin")))
}

/// The icons kept as `name`, if they're `sizes` big.
pub fn read(name: &str, sizes: &[u32]) -> Icons {
    let bytes = path(name).and_then(|path| std::fs::read(path).ok());
    bytes
        .and_then(|bytes| parse(&bytes, sizes))
        .unwrap_or_default()
}

/// The one icon kept as `name`, `size` big, whose key starts with `start`, without reading the
/// others.
pub fn pick(name: &str, size: u32, start: &str) -> Option<Pixmap> {
    let file = std::fs::File::open(path(name)?).ok()?;
    pick_from(std::io::BufReader::new(file), size, start)
}

fn pick_from(mut from: impl Read + Seek, size: u32, start: &str) -> Option<Pixmap> {
    let number = |from: &mut dyn Read| {
        let mut bytes = [0; 4];
        from.read_exact(&mut bytes).ok()?;
        Some(u32::from_le_bytes(bytes))
    };
    let magic = number(&mut from)?.to_le_bytes();
    if &magic != MAGIC || number(&mut from)? != 1 || number(&mut from)? != size || size > LARGEST {
        return None;
    }
    let mut pixels = vec![0; (size * size * 4) as usize];
    loop {
        let long = number(&mut from)?;
        // No key is anywhere near as long: the file is broken.
        if long > 4096 {
            return None;
        }
        let mut key = vec![0; long as usize];
        from.read_exact(&mut key).ok()?;
        if key.starts_with(start.as_bytes()) {
            from.read_exact(&mut pixels).ok()?;
            return Pixmap::from_vec(pixels, IntSize::from_wh(size, size)?);
        }
        from.seek_relative(pixels.len() as i64).ok()?;
    }
}

/// How long ago those were written; None if there are none.
pub fn age(name: &str) -> Option<Duration> {
    let written = std::fs::metadata(path(name)?).ok()?.modified().ok()?;
    Some(written.elapsed().unwrap_or_default())
}

/// Keeps `icons`, each `sizes` big, as `name`. One that lacks a size is left out.
pub fn write<'a>(
    name: &str,
    sizes: &[u32],
    icons: impl IntoIterator<Item = (&'a str, Vec<&'a Pixmap>)>,
) {
    if let Some(path) = path(name) {
        let _ = write_to(&path, &format(sizes, icons));
    }
}

/// Written whole before it takes the old one's place.
fn write_to(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let copy = path.with_extension("new");
    std::fs::write(&copy, bytes)?;
    std::fs::rename(&copy, path)
}

fn format<'a>(
    sizes: &[u32],
    icons: impl IntoIterator<Item = (&'a str, Vec<&'a Pixmap>)>,
) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    let number = |out: &mut Vec<u8>, n: usize| out.extend((n as u32).to_le_bytes());
    number(&mut out, sizes.len());
    for &size in sizes {
        number(&mut out, size as usize);
    }
    for (key, pictures) in icons {
        let fits = |(picture, &size): (&&Pixmap, &u32)| {
            (picture.width(), picture.height()) == (size, size)
        };
        if pictures.len() != sizes.len() || !pictures.iter().zip(sizes).all(fits) {
            continue;
        }
        number(&mut out, key.len());
        out.extend(key.as_bytes());
        for picture in pictures {
            out.extend(picture.data());
        }
    }
    out
}

/// What `bytes` hold, if they're icons `sizes` big, as far as they make sense.
fn parse(bytes: &[u8], sizes: &[u32]) -> Option<Icons> {
    let mut rest = bytes.strip_prefix(MAGIC)?;
    fn take<'a>(rest: &mut &'a [u8], long: usize) -> Option<&'a [u8]> {
        let (taken, left) = rest.split_at_checked(long)?;
        *rest = left;
        Some(taken)
    }
    fn number(rest: &mut &[u8]) -> Option<u32> {
        Some(u32::from_le_bytes(take(rest, 4)?.try_into().ok()?))
    }
    if number(&mut rest)? as usize != sizes.len() {
        return None;
    }
    for &size in sizes {
        if number(&mut rest)? != size || size == 0 || size > LARGEST {
            return None;
        }
    }
    let mut icons = Icons::new();
    while !rest.is_empty() {
        let one = |rest: &mut &[u8]| {
            let long = number(rest)? as usize;
            let key = String::from_utf8(take(rest, long)?.to_vec()).ok()?;
            let mut pictures = Vec::with_capacity(sizes.len());
            for &size in sizes {
                let data = take(rest, (size * size * 4) as usize)?.to_vec();
                pictures.push(Pixmap::from_vec(data, IntSize::from_wh(size, size)?)?);
            }
            Some((key, pictures))
        };
        let Some((key, pictures)) = one(&mut rest) else {
            // The end is missing: what came before it stands.
            break;
        };
        icons.insert(key, pictures);
    }
    Some(icons)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiny_skia::Color;

    fn picture(size: u32, shade: u8) -> Pixmap {
        let mut picture = Pixmap::new(size, size).unwrap();
        picture.fill(Color::from_rgba8(shade, 20, 200, 255));
        picture
    }

    #[test]
    fn icons_come_back_as_they_were_kept() {
        let (small, large) = (picture(5, 10), picture(9, 40));
        let (other_small, other_large) = (picture(5, 90), picture(9, 120));
        let sizes = [5, 9];
        let bytes = format(
            &sizes,
            [
                ("chrome", vec![&small, &large]),
                ("ελληνικά", vec![&other_small, &other_large]),
                // The wrong size, or not at every one: left out.
                ("odd", vec![&large, &large]),
                ("half", vec![&small]),
            ],
        );
        let back = parse(&bytes, &sizes).unwrap();
        assert_eq!(back.len(), 2);
        assert!(back["chrome"][0] == small && back["chrome"][1] == large);
        assert!(back["ελληνικά"][1] == other_large);
        // For other sizes they're no use.
        assert!(parse(&bytes, &[5]).is_none() && parse(&bytes, &[5, 10]).is_none());
    }

    #[test]
    fn one_icon_is_found_without_the_others() {
        let (a, b) = (picture(6, 10), picture(6, 80));
        let bytes = format(&[6], [("app1\tOne", vec![&a]), ("app2\tTwo", vec![&b])]);
        let pick = |start: &str, size| pick_from(std::io::Cursor::new(&bytes), size, start);
        assert!(pick("app2\t", 6).unwrap() == b);
        assert!(pick("app1\t", 6).unwrap() == a);
        assert!(pick("app3\t", 6).is_none() && pick("app1\t", 7).is_none());
        for cut in 0..bytes.len() {
            let found = pick_from(std::io::Cursor::new(&bytes[..cut]), 6, "app2\t");
            assert!(found.is_none());
        }
    }

    #[test]
    fn a_broken_file_gives_what_is_whole_and_never_more() {
        let one = picture(6, 10);
        let bytes = format(&[6], [("a", vec![&one]), ("b", vec![&one])]);
        for cut in 0..bytes.len() {
            let back = parse(&bytes[..cut], &[6]).unwrap_or_default();
            assert!(back.values().all(|pictures| pictures[0] == one));
        }
        assert_eq!(parse(&bytes[..bytes.len() - 1], &[6]).unwrap().len(), 1);
        assert!(parse(b"", &[6]).is_none() && parse(b"nonsense", &[6]).is_none());
        // A key that claims to be longer than the file.
        let mut wild = format(&[6], []);
        wild.extend(u32::MAX.to_le_bytes());
        assert!(parse(&wild, &[6]).unwrap().is_empty());
    }
}
