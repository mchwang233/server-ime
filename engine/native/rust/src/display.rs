// SPDX-License-Identifier: GPL-3.0-or-later
//! Platform candidate IDs and their compact v1 JSON representation.
use std::io::{self, Write};

const MAX_COUNT: usize = 200;
const MAX_PREFIX: usize = 128;
const MAX_TEXT_BYTES: usize = 1024 * 1024;

// Match json.dumps(ensure_ascii=False). UTF-8 continuation bytes cannot
// contain quotes, backslashes or ASCII controls, so copy ordinary runs intact.
fn escape(dst: &mut &mut [u8], text: &[u8]) -> io::Result<()> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut start = 0;
    for (i, &b) in text.iter().enumerate() {
        let escaped: &[u8] = match b {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            b'\t' => b"\\t",
            8 => b"\\b",
            12 => b"\\f",
            0..=31 => &[
                b'\\',
                b'u',
                b'0',
                b'0',
                HEX[(b >> 4) as usize],
                HEX[(b & 15) as usize],
            ],
            _ => continue,
        };
        dst.write_all(&text[start..i])?;
        dst.write_all(escaped)?;
        start = i + 1;
    }
    dst.write_all(&text[start..])
}

fn display(prefix: &[u8], texts: &[u8], count: usize, out: &mut [u8]) -> io::Result<usize> {
    let capacity = out.len();
    let mut dst = &mut *out;
    for i in 0..count {
        dst.write_all(prefix)?;
        write!(dst, "{i}\0")?;
    }

    // Reuse the exact ID and decimal index just written, without retaining
    // a second list or formatting each index again.
    let id_bytes = capacity - dst.len();
    let (ids, mut json) = out.split_at_mut(id_bytes);
    let mut words = texts.split(|&b| b == 0);
    json.write_all(b"[")?;
    for (i, id) in ids.split(|&b| b == 0).take(count).enumerate() {
        let word = words
            .next()
            .filter(|s| !s.is_empty())
            .ok_or(io::ErrorKind::InvalidInput)?;
        if i != 0 {
            json.write_all(b",")?;
        }
        json.write_all(b"{\"id\":\"")?;
        json.write_all(id)?;
        json.write_all(b"\",\"text\":\"")?;
        escape(&mut json, word)?;
        json.write_all(b"\",\"annotation\":\"\",\"index\":")?;
        json.write_all(&id[prefix.len()..])?;
        json.write_all(b"}")?;
    }
    if words.next().is_some() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    json.write_all(b"]")?;
    Ok(capacity - json.len())
}

/// Write count NUL-terminated IDs followed by one JSON array without a final
/// NUL. Return the number of bytes used, or -1 to discard output and fall back.
///
/// # Safety
/// Both input pointers must be readable for the corresponding byte lengths.
/// The caller supplies capacity initialized, exclusively writable output
/// bytes disjoint from both inputs. No pointers or input data are retained.
#[no_mangle]
pub unsafe extern "C" fn sime_display_v1(
    prefix: *const u8,
    prefix_len: usize,
    texts: *const u8,
    texts_len: usize,
    count: usize,
    out: *mut u8,
    capacity: usize,
) -> isize {
    if prefix.is_null()
        || texts.is_null()
        || out.is_null()
        || !(1..=MAX_PREFIX).contains(&prefix_len)
        || !(1..=MAX_COUNT).contains(&count)
        || !(2 * count - 1..=MAX_TEXT_BYTES).contains(&texts_len)
        || capacity < texts_len
        || capacity > isize::MAX as usize
    {
        return -1;
    }
    let prefix = unsafe { std::slice::from_raw_parts(prefix, prefix_len) };
    let texts = unsafe { std::slice::from_raw_parts(texts, texts_len) };
    if !prefix
        .iter()
        .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
        || std::str::from_utf8(texts).is_err()
    {
        return -1;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(out, capacity) };
    display(prefix, texts, count, out).map_or(-1, |used| used as isize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(prefix: &[u8], texts: &[u8], count: usize, out: &mut [u8]) -> isize {
        unsafe {
            sime_display_v1(
                prefix.as_ptr(),
                prefix.len(),
                texts.as_ptr(),
                texts.len(),
                count,
                out.as_mut_ptr(),
                out.len(),
            )
        }
    }

    #[test]
    fn utf8_and_json_escapes() {
        let texts = "你好𠀀/\u{2028}\0\"\\\n\r\t\x08\x0c\x01\x0b\x1f\x7f";
        let expected = concat!(
            "aZ-_9:1:0\0aZ-_9:1:1\0",
            "[{\"id\":\"aZ-_9:1:0\",\"text\":\"你好𠀀/\u{2028}\",\"annotation\":\"\",\"index\":0},",
            "{\"id\":\"aZ-_9:1:1\",\"text\":\"\\\"\\\\\\n\\r\\t\\b\\f\\u0001\\u000b\\u001f\x7f\",\"annotation\":\"\",\"index\":1}]"
        );
        let mut out = [0xaa; 512];
        let used = run(b"aZ-_9:1:", texts.as_bytes(), 2, &mut out);
        assert_eq!(used, expected.len() as isize);
        assert_eq!(&out[..expected.len()], expected.as_bytes());
        assert_eq!(out[expected.len()], 0xaa);
    }

    #[test]
    fn all_indices_including_three_digit_positions() {
        let mut out = [0; 32 * 1024];
        let texts = ["x"; 200].join("\0");
        let used = run(b"a:23:", texts.as_bytes(), 200, &mut out);
        let mut expected = String::new();
        for i in 0..200 {
            expected.push_str(&format!("a:23:{i}\0"));
        }
        let rows: Vec<_> = (0..200)
            .map(|i| format!(r#"{{"id":"a:23:{i}","text":"x","annotation":"","index":{i}}}"#))
            .collect();
        expected.push_str(&format!("[{}]", rows.join(",")));
        assert_eq!(used, expected.len() as isize);
        assert_eq!(&out[..expected.len()], expected.as_bytes());
    }

    #[test]
    fn short_buffers_never_touch_the_guard() {
        let mut out = [0; 256];
        let encode = |buf: &mut [u8]| run(b"x:3:", b"abc\0\x01\"xyz", 2, buf);
        let used = encode(&mut out);
        assert!(used > 0);
        for cap in 0..used as usize {
            out.fill(0xaa);
            assert_eq!(encode(&mut out[..cap]), -1);
            assert!(out[cap..].iter().all(|&b| b == 0xaa));
        }
        assert_eq!(encode(&mut out[..used as usize]), used);
    }

    #[test]
    fn malformed_prefix_texts_and_counts_request_fallback() {
        let mut out = [0; 1024];
        for prefix in [
            b"".as_slice(),
            b"a b",
            b"x\"",
            b"\0",
            b"\\",
            b"\xff",
            &[b'x'; MAX_PREFIX + 1],
        ] {
            assert_eq!(run(prefix, b"a", 1, &mut out), -1);
        }
        for (texts, count) in [
            (b"".as_slice(), 1),
            (b"x", 0),
            (b"abc", 2),
            (b"abc\0def", 1),
            (b"\0abc", 2),
            (b"abc\0", 2),
            (b"abc\0\0def", 3),
            (b"x\0\xff", 2),
            (b"\xc0\x80", 1),
            (b"\xed\xa0\x80", 1),
            (b"x", usize::MAX),
        ] {
            assert_eq!(run(b"a:1:", texts, count, &mut out), -1);
        }
        let texts = ["x"; 201].join("\0");
        assert_eq!(run(b"a:1:", texts.as_bytes(), 201, &mut [0; 32768]), -1);
    }
}
