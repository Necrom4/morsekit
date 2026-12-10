use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Debug)]
struct Row {
    start: usize,
    end: usize,
    boundaries: Vec<(usize, usize)>,
}

pub(crate) struct TextLayout<'a> {
    text: &'a str,
    rows: Vec<Row>,
}

impl<'a> TextLayout<'a> {
    pub(crate) fn new(text: &'a str, width: u16) -> Self {
        let width = usize::from(width.max(1));
        let mut rows = Vec::new();
        let mut start = 0;
        let mut column = 0;
        let mut boundaries = vec![(0, 0)];
        for (offset, grapheme) in text.grapheme_indices(true) {
            if grapheme == "\n" {
                rows.push(Row {
                    start,
                    end: offset,
                    boundaries,
                });
                start = offset + grapheme.len();
                column = 0;
                boundaries = vec![(start, 0)];
                continue;
            }
            let cells = UnicodeWidthStr::width(grapheme);
            if column > 0 && column + cells > width {
                rows.push(Row {
                    start,
                    end: offset,
                    boundaries,
                });
                start = offset;
                column = 0;
                boundaries = vec![(offset, 0)];
            }
            column += cells;
            boundaries.push((offset + grapheme.len(), column));
        }
        let end = text.len();
        if column >= width {
            rows.push(Row {
                start,
                end,
                boundaries,
            });
            rows.push(Row {
                start: end,
                end,
                boundaries: vec![(end, 0)],
            });
        } else {
            rows.push(Row {
                start,
                end,
                boundaries,
            });
        }
        Self { text, rows }
    }

    pub(crate) fn position(&self, cursor: usize) -> (usize, usize) {
        self.rows
            .iter()
            .enumerate()
            .rev()
            .find_map(|(row, data)| {
                data.boundaries
                    .iter()
                    .find(|(offset, _)| *offset == cursor)
                    .map(|(_, column)| (row, *column))
            })
            .expect("cursor must be at a grapheme boundary")
    }

    pub(crate) fn vertical(&self, cursor: usize, down: bool, preferred: usize) -> usize {
        let (row, _) = self.position(cursor);
        let target = if down {
            (row + 1).min(self.rows.len() - 1)
        } else {
            row.saturating_sub(1)
        };
        if target == row {
            return if down { self.text.len() } else { 0 };
        }
        self.rows[target]
            .boundaries
            .iter()
            .rev()
            .find(|(offset, column)| *column <= preferred && self.position(*offset).0 == target)
            .unwrap_or(&self.rows[target].boundaries[0])
            .0
    }

    pub(crate) fn lines(&self) -> impl Iterator<Item = &'a str> + '_ {
        self.rows.iter().map(|row| &self.text[row.start..row.end])
    }
}

#[cfg(test)]
mod tests {
    use super::TextLayout;

    #[test]
    fn layout_tracks_wraps_newlines_and_wide_characters() {
        let layout = TextLayout::new("a界b\n\nend", 3);
        assert_eq!(
            layout.lines().collect::<Vec<_>>(),
            ["a界", "b", "", "end", ""]
        );
        assert_eq!(layout.position(4), (1, 0));
        assert_eq!(layout.position(6), (2, 0));
        assert_eq!(layout.position(7), (3, 0));
        assert_eq!(layout.vertical(4, true, 0), 6);
    }

    #[test]
    fn vertical_movement_targets_wrapped_rows_and_preserves_spaces() {
        let layout = TextLayout::new(" ab cd ", 3);
        assert_eq!(layout.lines().collect::<Vec<_>>(), [" ab", " cd", " "]);
        assert_eq!(layout.position(3), (1, 0));
        assert_eq!(layout.vertical(4, false, 1), 1);
        assert_eq!(layout.vertical(4, true, 1), 7);
    }

    #[test]
    fn full_row_followed_by_newline_does_not_add_a_blank_row() {
        let layout = TextLayout::new("abc\nx", 3);
        assert_eq!(layout.lines().collect::<Vec<_>>(), ["abc", "x"]);
        assert_eq!(layout.position(3), (0, 3));
        assert_eq!(layout.position(4), (1, 0));
    }

    #[test]
    fn vertical_movement_at_document_boundaries_goes_to_start_or_end() {
        let layout = TextLayout::new("first\nlast", 20);
        assert_eq!(layout.vertical(2, false, 2), 0);
        assert_eq!(layout.vertical(7, true, 1), 10);
    }
}
