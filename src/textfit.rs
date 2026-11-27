//! Measures text with Iced's own font system so table cells can tell when a
//! string won't fit its column, and shorten it with an ellipsis.

use std::cell::RefCell;
use std::collections::HashMap;

use iced::advanced::graphics::text::Paragraph;
use iced::advanced::text::{LineHeight, Paragraph as _, Shaping, Text, Wrapping};
use iced::alignment::{Horizontal, Vertical};
use iced::{Pixels, Size};

use crate::style;

const ELLIPSIS: &str = "…";
const CACHE_LIMIT: usize = 20_000;

thread_local! {
    static WIDTHS: RefCell<HashMap<(String, u32), f32>> = RefCell::new(HashMap::new());
}

/// Rendered width of `s` at `size` px in the UI font, on one line.
pub fn width(s: &str, size: f32) -> f32 {
    let key = (s.to_string(), size.to_bits());
    if let Some(w) = WIDTHS.with(|c| c.borrow().get(&key).copied()) {
        return w;
    }
    let w = Paragraph::with_text(Text {
        content: s,
        bounds: Size::INFINITY,
        size: Pixels(size),
        line_height: LineHeight::default(),
        font: style::FONT,
        horizontal_alignment: Horizontal::Left,
        vertical_alignment: Vertical::Top,
        shaping: Shaping::Basic,
        wrapping: Wrapping::None,
    })
    .min_width();
    WIDTHS.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() > CACHE_LIMIT {
            c.clear();
        }
        c.insert(key, w);
    });
    w
}

/// `None` if `s` fits in `max` px; otherwise the longest prefix that fits, plus "…".
pub fn fit(s: &str, size: f32, max: f32) -> Option<String> {
    if width(s, size) <= max {
        return None;
    }
    let bounds: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
    // Binary search for the most characters that still fit with the ellipsis.
    let (mut lo, mut hi) = (0usize, bounds.len() - 1);
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let candidate = format!("{}{ELLIPSIS}", s[..bounds[mid]].trim_end());
        if width(&candidate, size) <= max {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    Some(format!("{}{ELLIPSIS}", s[..bounds[lo]].trim_end()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_fits_and_long_text_is_shortened() {
        assert!(width("MMMM", 14.0) > width("iiii", 14.0));
        assert_eq!(fit("short", 14.0, 500.0), None);
        let long = "A very long audiobook file name that will not fit.mp3";
        let cut = fit(long, 14.0, 120.0).expect("should be shortened");
        assert!(cut.ends_with('…'), "{cut}");
        assert!(width(&cut, 14.0) <= 120.0, "{cut}");
        assert!(long.starts_with(cut.trim_end_matches('…')));
    }
}
