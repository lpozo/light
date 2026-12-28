use super::transcript::Row;
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Point {
    line: usize,
    col: usize,
}

#[derive(Clone, Copy)]
pub(super) struct Selection {
    anchor: Point,
    focus: Point,
}

impl Selection {
    fn ordered(&self) -> (Point, Point) {
        if (self.anchor.line, self.anchor.col) <= (self.focus.line, self.focus.col) {
            (self.anchor, self.focus)
        } else {
            (self.focus, self.anchor)
        }
    }

    fn cols_on(&self, line: usize) -> Option<(usize, usize)> {
        let (start, end) = self.ordered();
        if line < start.line || line > end.line {
            return None;
        }
        let from = if line == start.line { start.col } else { 0 };
        let to = if line == end.line {
            end.col + 1
        } else {
            usize::MAX
        };
        Some((from, to))
    }
}

impl App {
    pub(super) fn begin_selection(&mut self, column: u16, row: u16) {
        let view = self.view.get();
        let inside = column >= view.x
            && column < view.x + view.width as u16
            && row >= view.y
            && row < view.y + view.height as u16;
        let point = if inside {
            self.point_at(column, row)
        } else {
            None
        };
        self.selection = point.map(|point| Selection {
            anchor: point,
            focus: point,
        });
    }

    pub(super) fn extend_selection(&mut self, column: u16, row: u16) {
        let Some(point) = self.point_at(column, row) else {
            return;
        };
        if let Some(selection) = self.selection.as_mut() {
            selection.focus = point;
        }
    }

    pub(super) fn finish_selection(&mut self) {
        let Some(selection) = self.selection else {
            return;
        };
        if selection.anchor == selection.focus {
            self.selection = None;
            return;
        }
        let text = selected_text(&self.transcript_lines(self.view.get().width), &selection);
        let message = match (self.copy)(&text) {
            Ok(()) => format!(
                "Copiado al portapapeles: {} caracteres.",
                text.chars().count()
            ),
            Err(err) => format!("No se pudo copiar: {err}"),
        };
        self.push(Kind::Info, message);
    }

    pub(super) fn highlighted(&self, line: Line<'static>, index: usize) -> Line<'static> {
        match self
            .selection
            .and_then(|selection| selection.cols_on(index))
        {
            Some((from, to)) => highlight(line, from, to),
            None => line,
        }
    }

    fn point_at(&self, column: u16, row: u16) -> Option<Point> {
        let view = self.view.get();
        if view.width == 0 || view.height == 0 {
            return None;
        }
        let last_row = view.y + view.height as u16 - 1;
        let last_column = view.x + view.width as u16 - 1;
        let offset = (row.clamp(view.y, last_row) - view.y) as usize;
        let rows = self.transcript_lines(view.width);
        let line = (view.top + offset).min(rows.len().checked_sub(1)?);
        let len = row_text(&rows[line]).chars().count();
        let col = (column.clamp(view.x, last_column) - view.x) as usize;
        Some(Point {
            line,
            col: col.min(len),
        })
    }
}

pub(super) fn selected_text(rows: &[Row], selection: &Selection) -> String {
    let (start, end) = selection.ordered();
    let mut text = String::new();
    for (index, row) in rows.iter().enumerate().take(end.line + 1).skip(start.line) {
        if index > start.line {
            text.push(if row.soft { ' ' } else { '\n' });
        }
        let chars: Vec<char> = row_text(row).chars().collect();
        let (from, to) = selection.cols_on(index).unwrap_or((0, 0));
        let from = from.max(row.indent).min(chars.len());
        let to = to.min(chars.len()).max(from);
        text.extend(&chars[from..to]);
    }
    text
}

fn row_text(row: &Row) -> String {
    row.line
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn highlight(line: Line<'static>, from: usize, to: usize) -> Line<'static> {
    let mut spans = Vec::new();
    let mut col = 0;
    for span in line.spans {
        let style = span.style;
        let mut piece = String::new();
        let mut piece_selected = false;
        for c in span.content.chars() {
            let selected = (from..to).contains(&col);
            col += 1;
            if !piece.is_empty() && selected != piece_selected {
                spans.push(styled(std::mem::take(&mut piece), style, piece_selected));
            }
            piece_selected = selected;
            piece.push(c);
        }
        if !piece.is_empty() {
            spans.push(styled(piece, style, piece_selected));
        }
    }
    Line {
        spans,
        style: line.style,
        alignment: line.alignment,
    }
}

fn styled(text: String, style: Style, selected: bool) -> Span<'static> {
    Span::styled(text, if selected { style.reversed() } else { style })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::style::Modifier;

    fn row(text: &str, soft: bool) -> Row {
        Row {
            line: Line::from(text.to_string()),
            soft,
            indent: 0,
        }
    }

    fn point(line: usize, col: usize) -> Point {
        Point { line, col }
    }

    #[test]
    fn soft_wrapped_rows_are_joined_with_spaces_and_hard_rows_with_newlines() {
        let rows = vec![
            row("instala la", false),
            row("variable", true),
            row("siguiente", false),
        ];
        let selection = Selection {
            anchor: point(0, 0),
            focus: point(2, 4),
        };
        assert_eq!(
            selected_text(&rows, &selection),
            "instala la variable\nsigui"
        );
    }

    #[test]
    fn a_selection_inside_one_row_copies_only_that_span() {
        let rows = vec![row("aaaa bbbb", false)];
        let selection = Selection {
            anchor: point(0, 5),
            focus: point(0, 8),
        };
        assert_eq!(selected_text(&rows, &selection), "bbbb");
    }

    #[test]
    fn highlight_marks_only_the_selected_columns() {
        let line = highlight(Line::from("hola mundo"), 5, 10);
        assert_eq!(line.spans.len(), 2);
        assert_eq!(line.spans[0].content, "hola ");
        assert_eq!(line.spans[1].content, "mundo");
        assert!(
            line.spans[1]
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );
        assert!(
            !line.spans[0]
                .style
                .add_modifier
                .contains(Modifier::REVERSED)
        );
    }
}
