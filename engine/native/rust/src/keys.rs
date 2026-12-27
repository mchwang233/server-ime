// SPDX-License-Identifier: GPL-3.0-or-later
//! Key decisions in an active Chinese composition. The IBus adapter handles
//! focus, modifiers used for global shortcuts and side effects. No input
//! string or candidate text crosses this interface.

const RETURN: u32 = 0xff0d;
const KP_ENTER: u32 = 0xff8d;
const KP_DECIMAL: u32 = 0xffae;
const KP_0: u32 = 0xffb0;
const KP_9: u32 = 0xffb9;
const UP: u32 = 0xff52;
const DOWN: u32 = 0xff54;
const PAGE_UP: u32 = 0xff55;
const PAGE_DOWN: u32 = 0xff56;

const DEFAULT: i32 = 0;
const COMMIT_RAW: i32 = 1;
const CANCEL_PASS: i32 = 2;
const HIGHLIGHT: i32 = 0x100;

/// ABI shared with product_controller.route_key. A printable result is a
/// character to insert. A negative result commits candidate (-result - 1).
/// HIGHLIGHT + index moves selection, including a partial last page.
#[no_mangle]
pub extern "C" fn sime_route_key_v2(
    key: u32,
    shifted: bool,
    commit_key: u32,
    composing: bool,
    literal_digits: bool,
    selected: u32,
    page_size: u32,
    count: u32,
) -> i32 {
    match key {
        RETURN | KP_ENTER if shifted || key != commit_key => CANCEL_PASS,
        RETURN | KP_ENTER if composing => COMMIT_RAW,
        KP_0..=KP_9 => (key - KP_0 + u32::from(b'0')) as i32,
        KP_DECIMAL if composing => i32::from(b'.'),
        UP | DOWN | PAGE_UP | PAGE_DOWN
            if composing && selected < count && count <= 200 && (1..=9).contains(&page_size) =>
        {
            let step = if matches!(key, PAGE_UP | PAGE_DOWN) {
                page_size
            } else {
                1
            };
            let next = if matches!(key, UP | PAGE_UP) {
                selected.saturating_sub(step)
            } else {
                (selected + step).min(count - 1)
            };
            HIGHLIGHT + next as i32
        }
        0x31..=0x39 if composing && !shifted && !literal_digits && (1..=9).contains(&page_size) => {
            let offset = key - u32::from(b'1');
            let start = selected - selected % page_size;
            if offset < page_size && selected < count && count <= 200 && start + offset < count {
                -1 - (start + offset) as i32
            } else {
                key as i32
            }
        }
        0x21..=0x7e => key as i32,
        _ => DEFAULT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_last_page_and_literal_keys() {
        let key = |k| sime_route_key_v2(k, false, RETURN, true, false, 6, 5, 7);
        assert_eq!(key(0x32), -7);
        assert_eq!(key(0x33), 0x33);
        assert_eq!(key(KP_0 + 2), 0x32);
        assert_eq!(key(KP_DECIMAL), 0x2e);
        assert_eq!(key(KP_ENTER), CANCEL_PASS);
        assert_eq!(key(RETURN), COMMIT_RAW);
        assert_eq!(key(PAGE_DOWN), HIGHLIGHT + 6);
        assert_eq!(key(PAGE_UP), HIGHLIGHT + 1);
        assert_eq!(key(UP), HIGHLIGHT + 5);
        assert_eq!(key(0xff51), DEFAULT);
    }
}
