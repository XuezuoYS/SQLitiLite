use super::*;
use std::collections::VecDeque;
use unicode_segmentation::UnicodeSegmentation;

fn body(area: Rect) -> Rect {
    Rect::new(4, 5, area.width - 8, area.height - 9)
}

fn cells(g: &str) -> usize {
    if g.starts_with(char::is_control) {
        1
    } else {
        g.width()
    }
}

struct Row {
    start: usize,
    end: usize,
    limit: usize,
}

impl Row {
    fn at(&self, text: &str, column: usize) -> usize {
        let mut x = 0;
        for (i, g) in text[self.start..self.end].grapheme_indices(true) {
            x += cells(g);
            if x > column {
                return self.start + i;
            }
        }
        self.limit
    }
}

// Keep just one page on either side of the cursor, even for very large fields.
fn window(text: &str, cursor: usize, r: Rect) -> (VecDeque<Row>, usize, usize) {
    let page = r.height as usize;
    let mut rows = VecDeque::new();
    // Earlier logical lines cannot affect wrapping in the visible page.
    let mut start = text[..cursor]
        .rmatch_indices('\n')
        .nth(page)
        .map_or(0, |(i, _)| i + 1);
    // Skip whole rows in long single-line ASCII values (including hex).
    let columns = r.width as usize - 1;
    if cursor - start > (page + 1) * columns
        && text[start..cursor]
            .bytes()
            .all(|b| (b' '..=b'~').contains(&b))
    {
        start += ((cursor - start) / columns - page) * columns;
    }
    let offset = start;
    let mut width = 0;
    let mut active = None;
    let mut previous = 0;
    for (i, g) in text[offset..]
        .grapheme_indices(true)
        .map(|(i, g)| (offset + i, g))
        .chain(std::iter::once((text.len(), "")))
    {
        let newline = matches!(g, "\n" | "\r" | "\r\n");
        let size = cells(g);
        if !newline && !g.is_empty() && width + size >= r.width as usize {
            if active.is_none() && rows.len() == page {
                rows.pop_front();
            }
            // At a soft break the shared byte offset belongs to the next row.
            rows.push_back(Row {
                start,
                end: i,
                limit: previous,
            });
            start = i;
            width = 0;
        }
        previous = i;
        if i == cursor || (i < cursor && cursor < i + g.len()) {
            active = Some((rows.len(), width));
        }
        if newline || g.is_empty() {
            if active.is_none() && rows.len() == page {
                rows.pop_front();
            }
            rows.push_back(Row {
                start,
                end: i,
                limit: i,
            });
            start = i + g.len();
            width = 0;
        } else {
            width += size;
        }
        if active.is_some_and(|(row, _)| rows.len() > row + page) {
            break;
        }
    }
    let (row, col) = active.unwrap_or_default();
    (rows, row, col)
}

pub(super) fn draw(f: &mut Frame, s: &Session, cursor: usize) {
    let form = s.form.as_ref().unwrap();
    let (name, text) = &form.fields[0];
    let area = f.area();
    let r = body(area);
    let dialog = Rect::new(1, 1, area.width - 2, area.height - 2);
    f.render_widget(Clear, dialog);
    f.render_widget(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .title("  编辑单元格  ")
            .style(style(MINT, BAR)),
        dialog,
    );
    label(
        f,
        r.x,
        2,
        r.width,
        &format!(
            "{}   {}",
            name,
            form.note.lines().next().unwrap_or_default()
        ),
        style(MINT, BAR),
    );
    label(
        f,
        r.x,
        3,
        r.width,
        "NULL 空值  text: 文本  hex: 二进制",
        style(DIM, BAR),
    );
    paint(f, r, BG);
    let (rows, active, col) = window(text, cursor, r);
    let top = active
        .saturating_sub(r.height as usize / 2)
        .min(rows.len().saturating_sub(r.height as usize));
    for (i, row) in rows.iter().enumerate().skip(top).take(r.height as usize) {
        let y = r.y + (i - top) as u16;
        let bg = if i == active { ACTIVE } else { BG };
        paint(f, Rect::new(r.x, y, r.width, 1), bg);
        label(
            f,
            r.x,
            y,
            r.width,
            &text[row.start..row.end],
            style(LIGHT, bg),
        );
    }
    f.set_cursor_position((r.x + col as u16, r.y + (active - top) as u16));
    if s.error.is_empty() {
        label(
            f,
            r.x,
            r.bottom(),
            r.width,
            "↑↓ 移动  PgUp/PgDn 翻页  Ctrl+U 清空",
            style(DIM, BAR),
        );
    } else {
        label(f, r.x, r.bottom(), r.width, &s.error, style(WARN, BAR));
    }
    label(
        f,
        r.x,
        r.bottom() + 1,
        r.width,
        "F2/^N 换行  Enter 暂存  Esc 取消",
        style(MINT, BAR),
    );
}

pub(super) fn input(text: &mut String, cursor: &mut usize, k: KeyEvent, area: Rect) -> bool {
    match k.code {
        K::F(2) => {}
        K::Char('n') if k.modifiers.contains(M::CONTROL) => {}
        K::Tab | K::BackTab => return true,
        K::Home | K::End if k.modifiers.contains(M::CONTROL) => {
            *cursor = if k.code == K::Home { 0 } else { text.len() };
            return true;
        }
        K::Up | K::Down | K::PageUp | K::PageDown | K::Home | K::End => {
            let r = body(area);
            let (rows, i, x) = window(text, *cursor, r);
            let last = rows.len() - 1;
            *cursor = match k.code {
                K::Home => rows[i].start,
                K::End => rows[i].limit,
                K::Up => rows[i.saturating_sub(1)].at(text, x),
                K::Down => rows[(i + 1).min(last)].at(text, x),
                K::PageUp => rows[i.saturating_sub(r.height as usize)].at(text, x),
                _ => rows[(i + r.height as usize).min(last)].at(text, x),
            };
            return true;
        }
        K::Left | K::Backspace => {
            let left = text[..*cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(0, |(i, _)| i);
            if k.code == K::Backspace {
                text.drain(left..*cursor);
            }
            *cursor = left;
            return true;
        }
        K::Right | K::Delete => {
            let right = *cursor + text[*cursor..].graphemes(true).next().map_or(0, str::len);
            if k.code == K::Delete {
                text.drain(*cursor..right);
            } else {
                *cursor = right;
            }
            return true;
        }
        _ => return false,
    }
    text.insert(*cursor, '\n');
    *cursor += 1;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn longValuesKeepPageBeforeCursor() {
        let r = Rect::new(0, 0, 40, 7);
        for text in ["a".repeat(39002), "abc\n".repeat(1000)] {
            let (rows, active, column) = window(&text, text.len(), r);
            assert_eq!(active, 7);
            assert_eq!(rows[active].at(&text, column), text.len());
            assert_eq!(
                rows[0].start,
                if column == 0 {
                    4000 - 7 * 4
                } else {
                    39000 - 7 * 39
                }
            );
        }
    }
    #[test]
    fn wrappedNavigation() {
        let mut text = format!("{}\r\n\n尾", "中".repeat(190));
        let mut cursor = 0;
        let area = Rect::new(0, 0, 48, 16);
        for (key, expected) in [
            (K::End, 18 * 3),
            (K::Right, 19 * 3),
            (K::PageDown, 8 * 19 * 3),
            (K::PageUp, 19 * 3),
            (K::Up, 0),
            (K::Down, 19 * 3),
            (K::PageDown, 8 * 19 * 3),
            (K::Down, 9 * 19 * 3),
            (K::End, 570),
            (K::Right, 572),
            (K::Down, 573),
            (K::Left, 572),
            (K::Backspace, 570),
        ] {
            assert!(input(
                &mut text,
                &mut cursor,
                KeyEvent::new(key, M::NONE),
                area
            ));
            assert_eq!(cursor, expected, "{key:?}");
        }
        assert!(text.ends_with("中\n尾"));
    }
}
