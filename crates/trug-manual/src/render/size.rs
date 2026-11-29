//! The pixel size of an image, read from its header.

/// The width and height of the image in `data`, for PNG, GIF, JPEG, WebP and
/// SVG. `None` when the format isn't recognised or the header is cut short.
pub(crate) fn size(data: &[u8]) -> Option<(u32, u32)> {
    let size = png(data)
        .or_else(|| gif(data))
        .or_else(|| jpeg(data))
        .or_else(|| webp(data))
        .or_else(|| svg(data))?;

    match size {
        (0, _) | (_, 0) => None,
        size => Some(size),
    }
}

/// `N` bytes of `data` from `at`.
fn bytes<const N: usize>(data: &[u8], at: usize) -> Option<[u8; N]> {
    data.get(at..at.checked_add(N)?)?.try_into().ok()
}

fn be16(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(|b| u32::from(u16::from_be_bytes(b)))
}

fn le16(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(|b| u32::from(u16::from_le_bytes(b)))
}

fn le24(data: &[u8], at: usize) -> Option<u32> {
    bytes(data, at).map(|[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
}

fn png(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") || bytes(data, 12)? != *b"IHDR" {
        return None;
    }

    let width = u32::from_be_bytes(bytes(data, 16)?);
    let height = u32::from_be_bytes(bytes(data, 20)?);
    Some((width, height))
}

fn gif(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(b"GIF87a") && !data.starts_with(b"GIF89a") {
        return None;
    }

    Some((le16(data, 6)?, le16(data, 8)?))
}

fn jpeg(data: &[u8]) -> Option<(u32, u32)> {
    if !data.starts_with(&[0xff, 0xd8]) {
        return None;
    }

    let mut at = 2usize;
    let mut rotated = false;

    loop {
        let [mark, marker] = bytes(data, at)?;

        if mark != 0xff {
            return None;
        }

        // Fill bytes before a marker.
        if marker == 0xff {
            at = at.checked_add(1)?;
            continue;
        }

        at = at.checked_add(2)?;

        match marker {
            0x01 | 0xd0..=0xd7 => continue,
            0xd9 | 0xda => return None,
            _ => {}
        }

        let len = usize::try_from(be16(data, at)?).ok()?;
        let body = data.get(at.checked_add(2)?..at.checked_add(len)?)?;

        match marker {
            0xe1 => rotated = rotated || exif_rotated(body).unwrap_or(false),
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                let height = be16(body, 1)?;
                let width = be16(body, 3)?;

                // Browsers apply the EXIF orientation, so a quarter turn swaps the sides.
                return Some(if rotated {
                    (height, width)
                } else {
                    (width, height)
                });
            }
            _ => {}
        }

        at = at.checked_add(len)?;
    }
}

/// Whether an APP1 segment's EXIF orientation turns the image a quarter.
fn exif_rotated(body: &[u8]) -> Option<bool> {
    let tiff = body.strip_prefix(b"Exif\0\0")?;

    let big = match bytes(tiff, 0)? {
        [b'M', b'M'] => true,
        [b'I', b'I'] => false,
        _ => return None,
    };

    let u16_at = |at: usize| {
        bytes(tiff, at).map(|b| {
            if big {
                u16::from_be_bytes(b)
            } else {
                u16::from_le_bytes(b)
            }
        })
    };

    let u32_at = |at: usize| {
        bytes(tiff, at).map(|b| {
            if big {
                u32::from_be_bytes(b)
            } else {
                u32::from_le_bytes(b)
            }
        })
    };

    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let count = usize::from(u16_at(ifd)?);

    for n in 0..count {
        let entry = ifd.checked_add(2)?.checked_add(n.checked_mul(12)?)?;

        if u16_at(entry)? == 0x0112 {
            let orientation = u16_at(entry.checked_add(8)?)?;
            return Some(matches!(orientation, 5..=8));
        }
    }

    Some(false)
}

fn webp(data: &[u8]) -> Option<(u32, u32)> {
    if bytes(data, 0)? != *b"RIFF" || bytes(data, 8)? != *b"WEBP" {
        return None;
    }

    match &bytes(data, 12)? {
        b"VP8 " => {
            if bytes(data, 23)? != [0x9d, 0x01, 0x2a] {
                return None;
            }

            Some((le16(data, 26)? & 0x3fff, le16(data, 28)? & 0x3fff))
        }
        b"VP8L" => {
            if bytes(data, 20)? != [0x2f] {
                return None;
            }

            let bits = u32::from_le_bytes(bytes(data, 21)?);
            let width = (bits & 0x3fff).checked_add(1)?;
            let height = ((bits >> 14) & 0x3fff).checked_add(1)?;
            Some((width, height))
        }
        b"VP8X" => Some((
            le24(data, 24)?.checked_add(1)?,
            le24(data, 27)?.checked_add(1)?,
        )),
        _ => None,
    }
}

fn svg(data: &[u8]) -> Option<(u32, u32)> {
    let text = std::str::from_utf8(data).ok()?;

    let rest = text.match_indices("<svg").find_map(|(at, _)| {
        let rest = text.get(at..)?.strip_prefix("<svg")?;
        rest.starts_with(|c: char| c.is_ascii_whitespace() || c == '>' || c == '/')
            .then_some(rest)
    })?;

    let (tag, _) = rest.split_once('>')?;

    let mut width = None;
    let mut height = None;
    let mut view_box = None;

    for (name, value) in attributes(tag) {
        match name {
            "width" => width = length(value),
            "height" => height = length(value),
            "viewBox" => view_box = boxed(value),
            _ => {}
        }
    }

    let (width, height) = match (width, height, view_box) {
        (Some(width), Some(height), _) => (width, height),
        (Some(width), None, Some((w, h))) => (width, width * h / w),
        (None, Some(height), Some((w, h))) => (height * w / h, height),
        (None, None, Some(size)) => size,
        _ => return None,
    };

    Some((pixels(width)?, pixels(height)?))
}

/// The `name="value"` pairs of a tag's text after its name.
fn attributes(mut tag: &str) -> impl Iterator<Item = (&str, &str)> {
    std::iter::from_fn(move || {
        loop {
            tag = tag.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '/');

            if tag.is_empty() {
                return None;
            }

            let end = tag
                .find(|c: char| c.is_ascii_whitespace() || c == '=')
                .unwrap_or(tag.len());
            let (name, rest) = tag.split_at(end);
            let rest = rest.trim_start();

            let Some(rest) = rest.strip_prefix('=') else {
                // An attribute without a value.
                tag = rest;

                if name.is_empty() {
                    return None;
                }

                continue;
            };

            let rest = rest.trim_start();
            let mut chars = rest.chars();

            let (value, rest) = match chars.next()? {
                quote @ ('"' | '\'') => chars.as_str().split_once(quote)?,
                _ => {
                    let end = rest
                        .find(|c: char| c.is_ascii_whitespace())
                        .unwrap_or(rest.len());
                    rest.split_at(end)
                }
            };

            tag = rest;
            return Some((name, value));
        }
    })
}

/// A length in user units: a plain number or pixels.
fn length(value: &str) -> Option<f64> {
    let value = value.trim();
    let value = value.strip_suffix("px").unwrap_or(value);
    positive(value)
}

fn positive(value: &str) -> Option<f64> {
    let value = value.trim().parse::<f64>().ok()?;
    (value.is_finite() && value > 0.0).then_some(value)
}

/// The width and height of a `viewBox`.
fn boxed(value: &str) -> Option<(f64, f64)> {
    let mut parts = value
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|part| !part.is_empty());
    let _x = parts.next()?;
    let _y = parts.next()?;
    let width = positive(parts.next()?)?;
    let height = positive(parts.next()?)?;
    Some((width, height))
}

fn pixels(value: f64) -> Option<u32> {
    let value = value.round();
    (value >= 1.0 && value <= f64::from(u32::MAX)).then_some(value as u32)
}

#[cfg(test)]
mod tests {
    use super::size;

    #[test]
    fn png() {
        let mut data = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        data.extend(640u32.to_be_bytes());
        data.extend(480u32.to_be_bytes());
        data.extend([8, 6, 0, 0, 0]);
        assert_eq!(size(&data), Some((640, 480)));
        assert_eq!(size(data.get(..20).unwrap()), None);
    }

    #[test]
    fn gif() {
        let mut data = b"GIF89a".to_vec();
        data.extend(300u16.to_le_bytes());
        data.extend(200u16.to_le_bytes());
        assert_eq!(size(&data), Some((300, 200)));
        data[4] = b'7';
        assert_eq!(size(&data), Some((300, 200)));
    }

    fn segment(marker: u8, body: &[u8]) -> Vec<u8> {
        let mut out = vec![0xff, marker];
        out.extend(
            u16::try_from(body.len().checked_add(2).unwrap())
                .unwrap()
                .to_be_bytes(),
        );
        out.extend(body);
        out
    }

    fn jpeg(app1: Option<Vec<u8>>, sof: u8) -> Vec<u8> {
        let mut data = vec![0xff, 0xd8];
        data.extend(segment(0xe0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        data.extend(app1.map(|app1| segment(0xe1, &app1)).unwrap_or_default());
        data.extend(segment(0xdb, &[0; 65]));
        // Precision, height 100, width 250, components.
        data.extend(segment(
            sof,
            &[8, 0, 100, 0, 250, 3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1],
        ));
        data.extend(segment(0xda, &[1, 1, 0, 0, 0x3f, 0]));
        data
    }

    fn exif(big: bool, orientation: u16) -> Vec<u8> {
        let u16 = |v: u16| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let u32 = |v: u32| {
            if big {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            }
        };
        let mut out = b"Exif\0\0".to_vec();
        out.extend(if big { b"MM" } else { b"II" });
        out.extend(u16(42));
        out.extend(u32(8));
        out.extend(u16(2));
        // ImageWidth, a LONG, then Orientation, a SHORT.
        out.extend(u16(0x0100));
        out.extend(u16(4));
        out.extend(u32(1));
        out.extend(u32(250));
        out.extend(u16(0x0112));
        out.extend(u16(3));
        out.extend(u32(1));
        out.extend(u16(orientation));
        out.extend([0, 0]);
        out.extend(u32(0));
        out
    }

    #[test]
    fn jpeg_baseline_and_progressive() {
        assert_eq!(size(&jpeg(None, 0xc0)), Some((250, 100)));
        assert_eq!(size(&jpeg(None, 0xc2)), Some((250, 100)));
        // A DHT segment is not a frame header.
        assert_eq!(size(&jpeg(None, 0xc4)), None);
    }

    #[test]
    fn jpeg_exif_orientation() {
        assert_eq!(size(&jpeg(Some(exif(false, 1)), 0xc0)), Some((250, 100)));
        assert_eq!(size(&jpeg(Some(exif(false, 3)), 0xc0)), Some((250, 100)));
        assert_eq!(size(&jpeg(Some(exif(false, 6)), 0xc0)), Some((100, 250)));
        assert_eq!(size(&jpeg(Some(exif(true, 8)), 0xc0)), Some((100, 250)));
        // Unreadable EXIF leaves the size alone.
        assert_eq!(
            size(&jpeg(Some(b"Exif\0\0XX".to_vec()), 0xc0)),
            Some((250, 100))
        );
    }

    #[test]
    fn jpeg_cut_short() {
        let data = jpeg(None, 0xc0);
        assert_eq!(size(data.get(..40).unwrap()), None);
    }

    fn riff(chunk: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut data = b"RIFF\0\0\0\0WEBP".to_vec();
        data.extend(chunk);
        data.extend(u32::try_from(body.len()).unwrap().to_le_bytes());
        data.extend(body);
        data
    }

    #[test]
    fn webp_lossy() {
        let mut body = vec![0, 0, 0, 0x9d, 0x01, 0x2a];
        body.extend(400u16.to_le_bytes());
        body.extend((300u16 | 0x4000).to_le_bytes());
        assert_eq!(size(&riff(b"VP8 ", &body)), Some((400, 300)));
    }

    #[test]
    fn webp_lossless() {
        let bits = (400u32 - 1) | ((300u32 - 1) << 14);
        let mut body = vec![0x2f];
        body.extend(bits.to_le_bytes());
        assert_eq!(size(&riff(b"VP8L", &body)), Some((400, 300)));
    }

    #[test]
    fn webp_extended() {
        let mut body = vec![0x10, 0, 0, 0];
        body.extend(&(1999u32).to_le_bytes()[..3]);
        body.extend(&(999u32).to_le_bytes()[..3]);
        assert_eq!(size(&riff(b"VP8X", &body)), Some((2000, 1000)));
    }

    #[test]
    fn svg() {
        let svg =
            |tag: &str| size(format!("<?xml version=\"1.0\"?>\n{tag}<rect/></svg>").as_bytes());

        assert_eq!(svg(r#"<svg width="120" height="40">"#), Some((120, 40)));
        assert_eq!(
            svg(r#"<svg width='120px' height='40.4px'>"#),
            Some((120, 40))
        );
        assert_eq!(
            svg(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 512 256">"#),
            Some((512, 256))
        );
        assert_eq!(
            svg(r#"<svg viewBox="0,0,512,256" width="100%">"#),
            Some((512, 256))
        );
        assert_eq!(
            svg(r#"<svg viewBox="0 0 512 256" width="128">"#),
            Some((128, 64))
        );
        assert_eq!(
            svg(r#"<svg viewBox="0 0 512 256" height="128">"#),
            Some((256, 128))
        );
        assert_eq!(
            svg("<svg\n  height=\"10\"\n  width=\"20\"\n>"),
            Some((20, 10))
        );
        assert_eq!(svg(r#"<svg width="10em" height="2em">"#), None);
        assert_eq!(svg("<svg>"), None);
        // `<svgx>` is another element.
        assert_eq!(
            svg(r#"<svgx width="1" height="1"><svg width="3" height="2">"#),
            Some((3, 2))
        );
    }

    #[test]
    fn unrecognised() {
        assert_eq!(size(b""), None);
        assert_eq!(size(b"BM\0\0\0\0"), None);
        assert_eq!(size(b"not an image at all"), None);
        assert_eq!(size(&[0xff, 0xd8, 0xff]), None);
    }
}
