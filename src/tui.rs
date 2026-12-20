use crate::{
    database::{Mode, PAGE_SIZES, clean, preview},
    session::{Action, Session},
    terminalInput::{Pending, navigation, workspaceKey},
};
use Action::*;
mod cellEditor;
mod sqlPanel;
use anyhow::{Result, ensure};
use crossterm::event::{self, Event, KeyCode as K, KeyEvent, KeyEventKind, KeyModifiers as M};
use ratatui::{
    Frame,
    layout::Rect,
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
};
use std::io::{IsTerminal, stdin, stdout};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;
const BG: Color = Color::Rgb(15, 25, 37);
const BAR: Color = Color::Rgb(25, 40, 56);

const LIGHT: Color = Color::Rgb(221, 232, 241);
const DIM: Color = Color::Rgb(145, 168, 188);
const MINT: Color = Color::Rgb(99, 227, 194);
const ACTIVE: Color = Color::Rgb(21, 69, 73);
const WARN: Color = Color::Rgb(255, 158, 133);
fn style(fg: Color, bg: Color) -> Style {
    Style::default().fg(fg).bg(bg)
}
fn paint(f: &mut Frame, r: Rect, bg: Color) {
    f.render_widget(Block::default().bg(bg), r)
}
fn label(f: &mut Frame, x: u16, y: u16, width: u16, s: &str, sty: Style) {
    let r = Rect::new(x, y, width, 1).intersection(f.area());
    if !r.is_empty() {
        f.render_widget(Paragraph::new(clean(s)).style(sty), r)
    }
}
fn keys(f: &mut Frame, r: Rect, pairs: &[(&str, &str)]) {
    let mut spans = vec![Span::raw(" ")];
    for (key, t) in pairs {
        spans.push(Span::styled(format!(" {key} "), style(MINT, ACTIVE).bold()));
        spans.push(Span::styled(format!(" {t}  "), style(LIGHT, BAR)));
    }
    f.render_widget(Paragraph::new(Line::from(spans)).bg(BAR), r)
}
const MIN_WIDTH: u16 = 48;
const MIN_HEIGHT: u16 = 16;

#[derive(Clone, Copy, PartialEq)]
enum Palette {
    Full,
    Basic,
    Mono,
}
fn palette() -> Palette {
    static PALETTE: std::sync::OnceLock<Palette> = std::sync::OnceLock::new();
    *PALETTE.get_or_init(|| {
        if std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty()) {
            Palette::Mono
        } else if crate::remoteTerminal()
            && !matches!(
                std::env::var("COLORTERM").as_deref(),
                Ok("truecolor" | "24bit")
            )
        {
            Palette::Basic
        } else {
            Palette::Full
        }
    })
}
fn adaptColors(f: &mut Frame, palette: Palette) {
    if palette == Palette::Full {
        return;
    }
    for cell in &mut f.buffer_mut().content {
        if palette == Palette::Mono {
            if cell.bg == MINT || cell.fg == WARN {
                cell.modifier.insert(ratatui::style::Modifier::REVERSED);
            }
            cell.bg = Color::Reset;
            cell.fg = Color::Reset;
        } else {
            cell.fg = match cell.fg {
                MINT => Color::LightCyan,
                WARN => Color::LightRed,
                BG => Color::Black,
                DIM => Color::Gray,
                Color::Rgb(255, 202, 133) => Color::LightYellow,
                Color::Rgb(209, 167, 255) => Color::LightMagenta,
                Color::Rgb(134, 201, 255) => Color::LightBlue,
                Color::Reset => Color::Reset,
                _ => Color::White,
            };
            cell.bg = match cell.bg {
                ACTIVE => Color::Blue,
                MINT => Color::LightCyan,
                BAR => Color::DarkGray,
                Color::Reset => Color::Reset,
                _ => Color::Black,
            };
        }
    }
}
fn tooSmall(r: Rect) -> bool {
    r.width < MIN_WIDTH || r.height < MIN_HEIGHT
}
pub(crate) fn draw(f: &mut Frame, s: &Session, side: bool, cursor: usize) {
    render(f, s, side, cursor);
    adaptColors(f, palette())
}
fn render(f: &mut Frame, s: &Session, side: bool, cursor: usize) {
    let area = f.area();
    let (w, h) = (area.width, area.height);
    paint(f, area, BG);
    if tooSmall(area) {
        label(f, 0, 0, w, "48×16  请扩大终端，操作已暂停", style(WARN, BG));
        return;
    }
    paint(f, Rect::new(0, 0, w, 3), BAR);
    if w >= 64 {
        label(f, 2, 1, 17, "◆ SQLitiLite", style(MINT, BAR).bold());
        label(f, 20, 1, w - 48, &s.name(), style(LIGHT, BAR).bold());
    } else {
        label(f, 1, 1, w - 28, &s.name(), style(LIGHT, BAR).bold());
    }
    let mode = s.mode();
    label(
        f,
        w - 26,
        1,
        25,
        &if s.backupOnly() {
            "备份只读".to_owned()
        } else {
            format!("{}  /  {} 项暂存", mode.label(), s.pending())
        },
        style(if mode == Mode::Full { WARN } else { MINT }, BAR).bold(),
    );
    let sideW = if s.objects.is_empty() {
        0
    } else if w >= 90 {
        23
    } else if side {
        20.min(w - 36)
    } else {
        0
    };
    if sideW > 0 {
        paint(f, Rect::new(0, 3, sideW, h - 6), BAR);
        label(
            f,
            2,
            4,
            sideW - 2,
            "数据库对象",
            style(if side { MINT } else { DIM }, BAR).bold(),
        );
        let pos = s
            .objects
            .iter()
            .position(|o| o.name == s.view.table)
            .unwrap_or(0);
        let start = pos.saturating_sub((h - 11) as usize);
        for (i, obj) in s
            .objects
            .iter()
            .skip(start)
            .take((h - 10) as usize)
            .enumerate()
        {
            let active = obj.name == s.view.table;
            let y = 6 + i as u16;
            let bg = if active { ACTIVE } else { BAR };
            paint(f, Rect::new(1, y, sideW - 2, 1), bg);
            label(
                f,
                2,
                y,
                sideW - 3,
                &format!(
                    "{} {}",
                    if active {
                        ">"
                    } else if obj.kind == "view" {
                        "v"
                    } else {
                        " "
                    },
                    obj.name
                ),
                style(if active { MINT } else { LIGHT }, bg),
            )
        }
    }
    let l = sideW + 2;
    let width = w - l - 2;
    let panel = sqlPanel::visible(s);
    if s.db.is_none() || (s.objects.is_empty() && !panel && s.pending() == 0) {
        let y = h / 2;
        let card = width.min(54);
        f.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .style(style(DIM, BAR)),
            Rect::new(l + (width - card) / 2, y - 4, card, 9),
        );
        let hints = if s.db.is_none() {
            [
                "本地 SQLite 数据库",
                "Ctrl+O  打开文件    Ctrl+K  新建数据库",
                "默认只读    F1  快捷键",
            ]
        } else if s.backupOnly() {
            ["备份只读", "此备份没有数据表", "F6 查询    Ctrl+O 打开文件"]
        } else {
            [
                "还没有数据表",
                if s.mode() == Mode::Read {
                    "F2  切换编辑模式    F8  新建表"
                } else {
                    "F8  创建第一张表"
                },
                "Ctrl+S  核对保存",
            ]
        };
        for (i, t) in hints.iter().enumerate() {
            let x = l + width.saturating_sub(t.width() as u16) / 2;
            label(
                f,
                x,
                y - 2 + i as u16 * 2,
                t.width() as u16,
                t,
                match i {
                    0 => style(LIGHT, BAR).bold(),
                    1 => style(MINT, BAR).bold(),
                    _ => style(DIM, BAR),
                },
            )
        }
    } else {
        let tab = if !s.view.query.is_empty() {
            "SQL"
        } else if s.view.schema {
            "结构"
        } else {
            "数据"
        };
        let page = format!("{}  z:{}行", s.pageLabel(), s.view.size());
        let pageWidth = page.width() as u16;
        let title = format!(
            "{}    /    {}    {}",
            s.view.table,
            tab,
            if s.view.filter.is_empty() && s.view.condition.is_empty() {
                String::new()
            } else {
                format!("筛选  {}", s.view.summary())
            }
        );
        label(
            f,
            l,
            4,
            width.saturating_sub(pageWidth),
            &title,
            style(if side { DIM } else { MINT }, BG).bold(),
        );
        label(
            f,
            w.saturating_sub(pageWidth + 1),
            4,
            pageWidth,
            &page,
            style(DIM, BG),
        );
        let header = if panel {
            let height = ((h - 10) / 3).clamp(2, 10);
            sqlPanel::draw(f, s, Rect::new(l, 5, width, height), cursor);
            6 + height
        } else {
            6
        };
        paint(f, Rect::new(l, header, width, 1), BAR);
        label(f, l + 1, header, 5, "#", style(DIM, BAR));
        let rows = (h - header - 6) as usize;
        let mono = palette() == Palette::Mono;
        let first = s.row.saturating_sub(rows - 1);
        for (n, _) in s.grid.rows.iter().skip(first).take(rows).enumerate() {
            let y = header + 1 + n as u16;
            let bg = if first + n == s.row { ACTIVE } else { BG };
            paint(f, Rect::new(l, y, width, 1), bg);
            label(
                f,
                l,
                y,
                6,
                &format!(
                    "{}{}{}",
                    if first + n == s.row { ">" } else { " " },
                    s.rowMark(first + n),
                    s.view.offset() + first + n + 1
                ),
                style(if first + n == s.row { MINT } else { DIM }, bg),
            )
        }
        let mut sizes = vec![];
        for (j, c) in s.grid.columns.iter().enumerate() {
            let longest = s
                .grid
                .rows
                .iter()
                .take(25)
                .map(|r| preview(&r[j]).width())
                .max()
                .unwrap_or(0);
            sizes.push((longest.max(c.name.width() + 2) + 2).clamp(7, 26) as u16);
        }
        let available = width - 6;
        let mut start = 0;
        let mut used = 0;
        for (i, size) in sizes.iter().enumerate().take(s.col + 1) {
            used += size;
            while used > available && start < i {
                used -= sizes[start];
                start += 1
            }
        }
        let mut x = l + 6;
        let mut space = available;
        let mut fit = 0;
        for size in &sizes[start..] {
            if *size > space {
                break;
            }
            space -= size;
            fit += 1
        }
        if fit > 0 {
            for (i, size) in sizes[start..start + fit].iter_mut().enumerate() {
                *size += space / fit as u16 + u16::from(i < (space as usize) % fit)
            }
        }
        let mut last = 0;
        for (j, c) in s.grid.columns.iter().enumerate().skip(start) {
            let size = sizes[j].min(w - 2 - x);
            if size < 4 || size < sizes[j] && j > start {
                break;
            }
            last = j + 1;
            let active = j == s.col && !side;
            let mut order = s.view.marker(&c.name);
            if order.is_empty() && c.pk {
                order.push_str(" *");
            }
            label(
                f,
                x + 1,
                header,
                size - 1,
                &format!("{}{order}", c.name),
                style(if active { MINT } else { LIGHT }, BAR).bold(),
            );
            for (n, r) in s.grid.rows.iter().skip(first).take(rows).enumerate() {
                let y = header + 1 + n as u16;
                let (fg, bg) = if first + n == s.row && active {
                    (BG, MINT)
                } else if s.anchor.is_some() && s.selected(first + n, j) {
                    (MINT, ACTIVE)
                } else if first + n == s.row {
                    (LIGHT, ACTIVE)
                } else if n % 2 == 1 {
                    (LIGHT, Color::Rgb(19, 31, 45))
                } else {
                    (LIGHT, BG)
                };
                paint(f, Rect::new(x, y, size, 1), bg);
                label(
                    f,
                    x + 1,
                    y,
                    size - 2,
                    &preview(&r[j]),
                    if mono && s.selected(first + n, j) {
                        style(fg, bg).reversed()
                    } else {
                        style(fg, bg)
                    },
                )
            }
            x += size;
        }
        if start > 0 {
            label(f, l + 5, header, 1, "<", style(MINT, BAR))
        }
        if last < s.grid.columns.len() {
            label(f, w - 2, header, 1, ">", style(MINT, BAR))
        }
        if s.grid.rows.is_empty() {
            label(f, l + 2, header + 1, width - 2, "暂无数据", style(DIM, BG))
        }
        if let Some(row) = s.grid.rows.get(s.row) {
            let c = &s.grid.columns[s.col];
            paint(f, Rect::new(l, h - 5, width, 2), BAR);
            label(
                f,
                l + 1,
                h - 5,
                width - 1,
                &format!(
                    "列 {}/{}   {}  {}    /    {}",
                    s.col + 1,
                    s.grid.columns.len(),
                    c.name,
                    c.kind,
                    preview(&row[s.col])
                ),
                style(MINT, BAR),
            );
            label(
                f,
                l + 1,
                h - 4,
                width - 1,
                &format!(
                    "本页 {} 行 / {} 列   保留 {} 代备份",
                    s.grid.rows.len(),
                    s.grid.columns.len(),
                    s.backups
                ),
                style(DIM, BAR),
            )
        }
    }
    let range = format!(
        "{}    Ctrl+C 复制    Ctrl+V 粘贴    Ctrl+F 填充    Esc 取消",
        s.selectionLabel()
    );
    let msg = if !s.error.is_empty() {
        &s.error
    } else if s.form.as_ref().is_some_and(|form| form.action == Query) {
        "单条只读查询    ^U 清空    PgUp/PgDn 翻页"
    } else if s.anchor.is_some() && s.mode() != Mode::Read {
        &range
    } else if !s.message.is_empty() {
        &s.message
    } else if let Some(note) = s.queueNotice() {
        note
    } else if s.pending() > 0 {
        "修改仅在内存中，Ctrl+S 核对保存"
    } else if s.db.is_none() {
        "支持相对路径和完整路径，Esc 取消"
    } else if s.mode() != Mode::Read && s.grid.ordinary {
        "Ctrl+N 新增行    Ctrl+E 复制行    Del 删除行    Ctrl+S 核对保存"
    } else {
        "Tab 切换区域    PgUp / PgDn 翻页    空格排序"
    };
    paint(f, Rect::new(0, h - 3, w, 1), BG);
    label(
        f,
        2,
        h - 3,
        w - 3,
        msg,
        style(if s.error.is_empty() { DIM } else { WARN }, BG),
    );
    paint(f, Rect::new(0, h - 2, w, 2), BAR);
    if panel {
        sqlPanel::footer(f, s, w, h);
    } else if w < 90 && s.db.is_some() {
        keys(
            f,
            Rect::new(0, h - 2, w, 1),
            &[
                ("?", "帮助"),
                if s.backupOnly() {
                    ("^O", "打开")
                } else {
                    ("2", "模式")
                },
                ("/", "筛选"),
                ("6", "SQL"),
                ("q", "退出"),
            ],
        );
        label(
            f,
            1,
            h - 1,
            w - 2,
            if s.mode() == Mode::Read {
                "Tab 对象   n/p 翻页   Enter 查看"
            } else {
                "Tab 对象   n/p 翻页   Enter 编辑   s 核对"
            },
            style(DIM, BAR),
        );
    } else if s.db.is_none() {
        keys(
            f,
            Rect::new(0, h - 2, w, 1),
            &[
                ("F1", "帮助"),
                ("^O", "打开"),
                ("^K", "新建库"),
                ("^B", "备份设置"),
                ("^Q", "退出"),
            ],
        );
    } else if s.backupOnly() {
        keys(
            f,
            Rect::new(0, h - 2, w, 1),
            &[
                ("F1", "帮助"),
                if s.hasOriginal() {
                    ("^R", "返回原库")
                } else {
                    ("^O", "打开")
                },
                ("F3", "筛选"),
                ("F4", "查看"),
                ("F5", "结构"),
                ("F6", "查询"),
                ("^X", "本页"),
                ("^A", "全表"),
                ("^Q", "退出"),
            ],
        );
    } else {
        keys(
            f,
            Rect::new(0, h - 2, w, 1),
            &[
                ("F1", "帮助"),
                ("^O", "打开"),
                ("F2", "模式"),
                ("F3", "筛选"),
                (
                    "F4",
                    if s.cellAction() == Inspect {
                        "查看"
                    } else {
                        "编辑"
                    },
                ),
                ("F5", "结构"),
                ("F6", "SQL"),
                ("^R", if s.hasOriginal() { "返回" } else { "备份" }),
                ("^S", "保存"),
                ("^Q", "退出"),
            ],
        );
    }
    if let Some(form) = &s.form {
        if matches!(form.action, Query | Recent) {
            return;
        }
        if form.action == Edit {
            return cellEditor::draw(f, s, cursor);
        }
        let mw = (w - if w < 60 { 2 } else { 6 }).min(if form.sql() { 100 } else { 78 });
        let mh = (h - 2).min(match form.action {
            Switch => 13,
            Settings => 15,
            BackupList => 12 + form.choices.len() as u16,
            _ => 24,
        });
        let r = Rect::new((w - mw) / 2, (h - mh) / 2, mw, mh);
        f.render_widget(Clear, r);
        f.render_widget(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .title(format!("  {}  ", form.title))
                .style(style(MINT, BAR)),
            r,
        );
        let x = r.x + 3;
        let y = r.y + 2;
        let width = mw - 6;
        let bottom = r.bottom() - 3;
        if form.action == Switch {
            for (i, name) in ["只读", "安全编辑", "完全放行"].iter().enumerate() {
                let n = i + 1;
                let current = form.fields[0].1 == n.to_string();
                let row = y + i as u16;
                let bg = if current { ACTIVE } else { BAR };
                paint(f, Rect::new(x, row, width, 1), bg);
                label(
                    f,
                    x,
                    row,
                    width,
                    &format!(
                        " F{n} / {n}    {name}  {}",
                        if current { "（当前）" } else { "" }
                    ),
                    style(if current { MINT } else { LIGHT }, bg),
                );
            }
            f.render_widget(
                Paragraph::new(form.note.lines().last().unwrap_or_default())
                    .style(style(WARN, BAR))
                    .wrap(Wrap { trim: false }),
                Rect::new(x, y + 4, width, 2),
            );
            label(
                f,
                x,
                bottom,
                width,
                "按对应键立即切换    Esc 取消",
                style(LIGHT, BAR),
            );
            return;
        }
        if form.sql() || form.action == Paste {
            drawEditor(f, s, r, cursor);
            return;
        }
        if form.action == Blob {
            let dump = crate::editing::dump(
                form.bytes.as_deref().unwrap(),
                form.offset,
                8,
                form.blobLines,
            );
            let top = r.y + 1;
            let visible = (bottom - top - 2) as usize;
            let skip = (form.blobLine + 1).saturating_sub(visible);
            let mut lines = dump.lines();
            let header = format!("{}  z:{}行", lines.next().unwrap(), form.blobLines);
            for (i, line) in std::iter::once(header.as_str())
                .chain(lines.skip(skip).take(visible))
                .enumerate()
            {
                let row = top + i as u16;
                if i == 0 {
                    label(f, x, row, width, line, style(MINT, BAR).bold());
                    continue;
                }
                let bg = if skip + i - 1 == form.blobLine {
                    ACTIVE
                } else if i % 2 == 0 {
                    BG
                } else {
                    BAR
                };
                paint(f, Rect::new(x, row, width, 1), bg);
                label(f, x, row, 10, &line[..8], style(DIM, bg));
                label(f, x + 11, row, 24, &line[11..35], style(LIGHT, bg));
                if width >= 45 {
                    label(f, x + 37, row, width - 37, &line[37..], style(MINT, bg));
                }
            }
            for (i, item) in form.choices.iter().enumerate() {
                let n = (i + 1).to_string();
                let selected = form.fields[0].1 == n;
                label(
                    f,
                    x + i as u16 * (width / 2),
                    bottom - 1,
                    width / 2,
                    &format!(" {n}  {item} "),
                    if selected {
                        style(BG, MINT).bold()
                    } else {
                        style(LIGHT, BAR)
                    },
                );
            }
            label(f, x, bottom, width, &s.error, style(WARN, BAR));
            keys(
                f,
                Rect::new(x - 1, bottom + 1, width + 2, 1),
                &[
                    ("Enter", "下一步"),
                    ("Esc", "取消"),
                    ("PgUp/Dn", "翻页"),
                    ("↑↓", "滚动"),
                ],
            );
            return;
        }
        if form.action == BackupList {
            let active = form.fields[0]
                .1
                .parse::<usize>()
                .unwrap_or(1)
                .saturating_sub(1);
            label(
                f,
                x,
                y,
                width,
                "选择备份    ·    只读浏览",
                style(MINT, BAR).bold(),
            );
            let count = (mh - 9) as usize;
            let start = (active + 1).saturating_sub(count);
            for (i, item) in form.choices.iter().enumerate().skip(start).take(count) {
                let row = y + 2 + (i - start) as u16;
                let bg = if i == active { ACTIVE } else { BG };
                paint(f, Rect::new(x, row, width, 1), bg);
                label(
                    f,
                    x + 1,
                    row,
                    4,
                    &format!("{:02}", i + 1),
                    style(if i == active { MINT } else { DIM }, bg),
                );
                label(
                    f,
                    x + 6,
                    row,
                    width - 6,
                    item,
                    style(if i == active { MINT } else { LIGHT }, bg),
                );
            }
            label(
                f,
                x,
                bottom - 2,
                width,
                "Ctrl+R 返回原库，文件还原由用户自行操作。",
                style(DIM, BAR),
            );
            label(f, x, bottom - 1, width, &s.error, style(WARN, BAR));
            keys(
                f,
                Rect::new(x - 1, bottom + 1, width + 2, 1),
                &[("↑↓", "选择"), ("Enter", "只读打开"), ("Esc", "取消")],
            );
            return;
        }
        let field = form.fields.get(form.focus);
        let textH = mh - if field.is_some() { 11 } else { 6 };
        let preview = if form.action == Table {
            textH
                .saturating_sub(4)
                .min(3 + (form.fields.len() as u16 - 3) / 2)
        } else if matches!(form.action, Insert | Index | Column | Filter | CsvTable) {
            textH.saturating_sub(4).min(form.fields.len() as u16)
        } else {
            0
        };
        let mut lines = String::new();
        if form.action == Table {
            lines.push_str("Ctrl+N 添加列   Ctrl+D 移除列   F3 切换类型\n");
        }
        for (i, item) in form.choices.iter().enumerate() {
            let num = (i + 1).to_string();
            let active = form.fields[0].1 == num;
            lines.push_str(&format!(
                "{} {num}    {}\n",
                if active { ">" } else { " " },
                clean(item)
            ));
        }
        if !lines.is_empty() {
            lines.push('\n')
        }
        lines.push_str(&form.note.lines().map(clean).collect::<Vec<_>>().join("\n"));
        f.render_widget(
            Paragraph::new(lines)
                .wrap(Wrap { trim: false })
                .scroll((form.offset as u16, 0))
                .style(style(LIGHT, BAR)),
            Rect::new(x, y, width, textH - preview),
        );
        if form.action == Table && preview > 0 {
            let focus = if form.focus < 3 {
                form.focus
            } else {
                3 + (form.focus - 3) / 2
            };
            let start = (focus + 1).saturating_sub(preview as usize);
            for i in start..start + preview as usize {
                let row = y + textH - preview + (i - start) as u16;
                let idx = if i < 3 { i } else { 3 + 2 * (i - 3) };
                let bg = if focus == i { ACTIVE } else { BG };
                paint(f, Rect::new(x, row, width, 1), bg);
                let name = match i {
                    0 => "表名".into(),
                    1 => "主键".into(),
                    2 => "快速输入".into(),
                    _ => format!("列 {:02}", i - 2),
                };
                let ty = match i {
                    1 => "INTEGER  PK",
                    3.. => &form.fields[idx + 1].1,
                    _ => "",
                };
                let value = &form.fields[idx].1;
                label(f, x + 1, row, 10, &name, style(DIM, bg));
                label(
                    f,
                    x + 12,
                    row,
                    width - 26,
                    if value.is_empty() { "—" } else { value },
                    style(if idx == form.focus { MINT } else { LIGHT }, bg),
                );
                label(
                    f,
                    x + width - 13,
                    row,
                    13,
                    ty,
                    style(
                        if i >= 3 && form.focus == idx + 1 {
                            MINT
                        } else {
                            DIM
                        },
                        bg,
                    ),
                );
            }
        } else if preview > 0 {
            let start = (form.focus + 1).saturating_sub(preview as usize);
            let nameWidth = if form.action == CsvTable {
                (width * 2 / 3).min(39)
            } else {
                width / 3
            };
            for (i, (name, value)) in form
                .fields
                .iter()
                .enumerate()
                .skip(start)
                .take(preview as usize)
            {
                let row = y + textH - preview + (i - start) as u16;
                let active = i == form.focus;
                let bg = if active { ACTIVE } else { BAR };
                paint(f, Rect::new(x, row, width, 1), bg);
                if active {
                    label(f, x, row, 1, ">", style(MINT, bg));
                }
                label(
                    f,
                    x + 2,
                    row,
                    nameWidth - 2,
                    name,
                    style(if active { MINT } else { DIM }, bg),
                );
                let text = if value.is_empty() {
                    if form.action == Insert {
                        "（默认值）".into()
                    } else {
                        "—".into()
                    }
                } else {
                    value.chars().take(width as usize).collect::<String>()
                };
                label(
                    f,
                    x + nameWidth,
                    row,
                    width - nameWidth,
                    &text,
                    style(if value.is_empty() { DIM } else { LIGHT }, bg),
                );
            }
        }
        if form.action == Settings {
            let value = &form.fields[0].1;
            label(
                f,
                x,
                bottom - 5,
                width,
                "按数字键选择保留代数",
                style(DIM, BAR),
            );
            let step = ((width - 3) / 8).min(5);
            for i in 1..=9 {
                let num = i.to_string();
                let selected = &num == value;
                let cell = if selected {
                    format!("[{num}]")
                } else {
                    format!(" {num} ")
                };
                label(
                    f,
                    x + (i - 1) * step,
                    bottom - 3,
                    3,
                    &cell,
                    if selected {
                        style(BG, MINT).bold()
                    } else {
                        style(LIGHT, BG)
                    },
                );
            }
        } else if let Some((name, value)) = field {
            label(
                f,
                x,
                bottom - 6,
                width,
                &format!(
                    "{}  ({}/{})  Tab 切换",
                    name,
                    form.focus + 1,
                    form.fields.len()
                ),
                style(MINT, BAR),
            );
            let end = cursor.min(value.len());
            let mut start = end;
            let mut cells = 0;
            for (i, c) in value[..end].char_indices().rev() {
                cells += unicode_width::UnicodeWidthChar::width(c).unwrap_or(1);
                if cells >= width.saturating_sub(4) as usize {
                    break;
                }
                start = i;
            }
            let before = &value[start..end];
            paint(f, Rect::new(x, bottom - 5, width, 1), BG);
            label(
                f,
                x + 1,
                bottom - 5,
                width - 2,
                &value[start..],
                style(LIGHT, BG),
            );
            f.set_cursor_position((x + 1 + clean(before).width() as u16, bottom - 5))
        }
        if !s.error.is_empty() {
            label(f, x, bottom - 1, width, &s.error, style(WARN, BAR))
        }
        let actions = [
            ("Enter", form.accept()),
            ("Esc", "取消"),
            if form.action == Settings {
                ("1-9", "代数")
            } else {
                ("PgUp/Dn", "滚动")
            },
        ];
        keys(
            f,
            Rect::new(x - 1, bottom + 1, width + 2, 1),
            if form.closeOnly() {
                &[("Esc", "关闭"), ("PgUp/Dn", "滚动")]
            } else {
                &actions
            },
        )
    }
}

fn drawSql(f: &mut Frame, value: &str, r: Rect, cursor: Option<usize>) -> (usize, usize) {
    use crate::sql::Tone;
    let focused = cursor.is_some();
    let cursor = cursor.unwrap_or(0);
    let (x, y, width, height) = (r.x, r.y, r.width, r.height);
    let cursor = value.floor_char_boundary(cursor.min(value.len()));
    let prefix = &value[..cursor];
    let active = prefix.matches('\n').count();
    let col = clean(prefix.rsplit('\n').next().unwrap_or_default()).width();
    let start = (active + 1).saturating_sub(height as usize);
    let left = col.saturating_sub((width - 8) as usize);
    paint(f, Rect::new(x, y, width, height), BG);
    let mut rows = vec![Vec::new(); height as usize];
    let mut row = 0;
    for (part, tone) in crate::sql::tokens(value) {
        let color = match tone {
            Tone::Keyword => MINT,
            Tone::String => Color::Rgb(255, 202, 133),
            Tone::Number => Color::Rgb(209, 167, 255),
            Tone::Comment => DIM,
            Tone::Name => Color::Rgb(134, 201, 255),
            Tone::Plain => LIGHT,
        };
        for (i, line) in part.split('\n').enumerate() {
            if i != 0 {
                row += 1;
            }
            if (start..start + height as usize).contains(&row) {
                let bg = if focused && row == active { ACTIVE } else { BG };
                rows[row - start].push(Span::styled(clean(line), style(color, bg)));
            }
        }
    }
    for (index, spans) in rows.into_iter().enumerate() {
        let n = start + index;
        if n > row {
            break;
        }
        let pos = y + index as u16;
        let bg = if focused && n == active { ACTIVE } else { BG };
        label(
            f,
            x,
            pos,
            5,
            &format!("{:>4}", n + 1),
            style(if focused && n == active { MINT } else { DIM }, bg),
        );
        f.render_widget(
            Paragraph::new(Line::from(spans))
                .bg(bg)
                .scroll((0, left.min(u16::MAX as usize) as u16)),
            Rect::new(x + 6, pos, width - 6, 1),
        );
    }
    if focused {
        f.set_cursor_position((x + 6 + (col - left) as u16, y + (active - start) as u16));
    }
    (active, col)
}

fn drawEditor(f: &mut Frame, s: &Session, r: Rect, cursor: usize) {
    let form = s.form.as_ref().unwrap();
    let value = &form.fields[0].1;
    let x = r.x + 2;
    let width = r.width - 4;
    let y = r.y + 5;
    let height = r.height - 10;
    f.render_widget(
        Paragraph::new(form.note.as_str())
            .wrap(Wrap { trim: false })
            .style(style(DIM, BAR)),
        Rect::new(x, r.y + 2, width, 2),
    );
    let (active, col) = drawSql(f, value, Rect::new(x, y, width, height), Some(cursor));
    let prefix = &value[..value.floor_char_boundary(cursor.min(value.len()))];
    if s.error.is_empty() {
        if form.sql() {
            let (_, items) = crate::sql::suggestions(prefix, &s.objects, &s.grid.columns);
            if !items.is_empty() {
                label(
                    f,
                    x,
                    r.bottom() - 5,
                    width,
                    &format!("F3/^G 补全  {}  {}", items[0], items[1..].join("   ")),
                    style(MINT, BAR),
                );
            }
        }
        label(
            f,
            x,
            r.bottom() - 4,
            width,
            &format!(
                "第 {} 行    第 {} 列    ·    {} B",
                active + 1,
                col + 1,
                value.len()
            ),
            style(DIM, BAR),
        );
    } else {
        f.render_widget(
            Paragraph::new(clean(&s.error))
                .wrap(Wrap { trim: false })
                .style(style(WARN, BAR)),
            Rect::new(x, r.bottom() - 5, width, 3),
        );
    }
    if width < 68 {
        label(
            f,
            x,
            r.bottom() - 2,
            width,
            if form.sql() {
                "Enter 提交  ^N 换行  ^T 格式化  Esc 取消"
            } else {
                "Enter 暂存  F2 换行  Tab 分列  Esc 取消"
            },
            style(MINT, BAR),
        );
        return;
    }
    keys(
        f,
        Rect::new(x, r.bottom() - 2, width, 1),
        &[
            ("Enter", form.accept()),
            ("F2", "换行"),
            ("Tab", if form.sql() { "缩进" } else { "分列" }),
            if form.sql() {
                ("F4", "格式化")
            } else {
                ("^U", "清空")
            },
            ("Esc", "取消"),
        ],
    );
}

fn input(s: &mut Session, mut k: KeyEvent, cursor: &mut usize, area: Rect) {
    if sqlPanel::input(s, k) {
        return;
    }
    let form = s.form.as_mut().unwrap();
    if form.action == Switch {
        if k.kind == KeyEventKind::Press && !k.modifiers.intersects(M::CONTROL | M::ALT) {
            let choice = match k.code {
                K::F(n @ 1..=3) => n.to_string(),
                K::Char(n @ '1'..='3') => n.to_string(),
                K::Esc => return s.cancel(),
                _ => return,
            };
            form.fields[0].1 = choice;
            s.submitInteractive();
        }
        return;
    }
    if form.action == Edit && cellEditor::input(&mut form.fields[0].1, cursor, k, area) {
        return;
    }
    if k.modifiers.contains(M::CONTROL) {
        k.code = match k.code {
            K::Char('g') if form.sql() || form.action == Table => K::F(3),
            K::Char('t') if form.sql() => K::F(4),
            K::Char('n') if form.sql() || form.action == Paste => K::F(2),
            other => other,
        };
    }
    if form.fields.is_empty() {
        k.code = match k.code {
            K::Char('n') | K::Down => K::PageDown,
            K::Char('p') | K::Up => K::PageUp,
            other => other,
        }
    }
    if matches!(form.action, BackupList | Recent) {
        let selected = form.fields[0].1.parse::<usize>().unwrap_or(1);
        let n = form.choices.len();
        let next = match k.code {
            K::Down | K::Tab => selected % n + 1,
            K::Up | K::BackTab => (selected + n - 2) % n + 1,
            K::Char(c @ '1'..='9') => (c as usize - '0' as usize).min(n),
            K::Enter if k.kind == KeyEventKind::Press => {
                s.submitInteractive();
                return;
            }
            K::Esc => {
                s.cancel();
                return;
            }
            _ => return,
        };
        form.fields[0].1 = next.to_string();
        *cursor = form.fields[0].1.len();
        return;
    }
    if form.action == Table {
        match k.code {
            K::Char(ch @ ('n' | 'd')) if k.modifiers.contains(M::CONTROL) => {
                form.designerColumn(ch == 'n');
                *cursor = form.fields[form.focus].1.len();
                return;
            }
            K::F(3) if form.focus >= 3 => {
                form.focus += form.focus % 2;
                let ty = &mut form.fields[form.focus].1;
                let types = ["TEXT", "INTEGER", "REAL", "NUMERIC", "BLOB"];
                *ty = types[types
                    .iter()
                    .position(|t| *t == ty)
                    .map_or(0, |n| (n + 1) % types.len())]
                .into();
                *cursor = ty.len();
                return;
            }
            _ => {}
        }
    }
    if form.sql() || form.action == Paste {
        let value = &mut form.fields[0].1;
        let lineStart = value[..*cursor].rfind('\n').map_or(0, |n| n + 1);
        let lineEnd = value[*cursor..]
            .find('\n')
            .map_or(value.len(), |n| *cursor + n);
        match k.code {
            K::F(4) if form.action != Paste => {
                match crate::sql::formatSql(value) {
                    Ok(text) => {
                        *value = text;
                        *cursor = value.len();
                        s.error.clear();
                    }
                    Err(e) => s.error = e.to_string(),
                }
                return;
            }
            K::F(3) if form.action != Paste => {
                let (len, items) =
                    crate::sql::suggestions(&value[..*cursor], &s.objects, &s.grid.columns);
                if let Some(item) = items.first() {
                    value.replace_range(*cursor - len..*cursor, item);
                    *cursor = *cursor - len + item.len();
                }
                return;
            }
            K::F(2) => {
                let indent = if form.action == Paste {
                    String::new()
                } else {
                    crate::sql::indent(&value[..*cursor])
                };
                value.insert(*cursor, '\n');
                *cursor += 1;
                value.insert_str(*cursor, &indent);
                *cursor += indent.len();
                return;
            }
            K::Tab => {
                let gap = if form.action == Paste { "\t" } else { "    " };
                value.insert_str(*cursor, gap);
                *cursor += gap.len();
                return;
            }
            K::Home => {
                *cursor = lineStart;
                return;
            }
            K::End => {
                *cursor = lineEnd;
                return;
            }
            K::Up | K::Down => {
                let col = value[lineStart..*cursor].chars().count();
                let (start, end) = if k.code == K::Up {
                    if lineStart == 0 {
                        return;
                    }
                    (
                        value[..lineStart - 1].rfind('\n').map_or(0, |i| i + 1),
                        lineStart - 1,
                    )
                } else {
                    if lineEnd == value.len() {
                        return;
                    }
                    (
                        lineEnd + 1,
                        value[lineEnd + 1..]
                            .find('\n')
                            .map_or(value.len(), |i| lineEnd + 1 + i),
                    )
                };
                *cursor = value[start..end]
                    .char_indices()
                    .nth(col)
                    .map_or(end, |(n, _)| start + n);
                return;
            }
            _ => {}
        }
    }
    match k.code {
        K::Char('z') if form.action == Blob => form.resizeBlob(nextSize(form.blobLines), 8),
        K::Up if form.action == Blob => form.blobLine = form.blobLine.saturating_sub(1),
        K::Down if form.action == Blob => {
            let lines = form.bytes.as_ref().unwrap().len().div_ceil(8);
            let count = lines
                .saturating_sub(form.offset * form.blobLines)
                .min(form.blobLines);
            form.blobLine = (form.blobLine + 1).min(count.saturating_sub(1));
        }
        K::PageDown | K::PageUp if form.action == Blob => form.blobPage(k.code == K::PageDown, 8),
        K::Esc => s.cancel(),
        K::Char('l') if k.modifiers.contains(M::CONTROL) && form.action == Query => s.ask(Recent),
        K::Enter if k.kind == KeyEventKind::Press => s.submitInteractive(),
        K::Char(ch @ '1'..='9')
            if form.action == Settings && !k.modifiers.intersects(M::CONTROL | M::ALT) =>
        {
            form.fields[0].1 = ch.to_string();
        }
        _ if form.action == Settings => {}
        K::PageDown => form.offset = form.offset.saturating_add(3).min(form.note.len()),
        K::PageUp => form.offset = form.offset.saturating_sub(3),
        _ if form.fields.is_empty() => {}
        K::Tab | K::BackTab | K::Up | K::Down => {
            let n = form.fields.len();
            form.focus = (form.focus
                + if matches!(k.code, K::Up | K::BackTab) {
                    n - 1
                } else {
                    1
                })
                % n;
            *cursor = form.fields[form.focus].1.len()
        }
        _ => {
            let value = &mut form.fields[form.focus].1;
            let left = value[..*cursor]
                .char_indices()
                .next_back()
                .map_or(0, |e| e.0);
            let right = *cursor + value[*cursor..].chars().next().map_or(0, char::len_utf8);
            match k.code {
                K::Char('u') if k.modifiers.contains(M::CONTROL) => {
                    value.clear();
                    *cursor = 0
                }
                K::Char(ch) if !k.modifiers.intersects(M::CONTROL | M::ALT) => {
                    if ((form.action == CsvTable && form.focus > 0) || !form.choices.is_empty())
                        && ch.is_ascii_digit()
                    {
                        value.clear();
                        *cursor = 0
                    }
                    value.insert(*cursor, ch);
                    *cursor += ch.len_utf8()
                }
                K::Left => *cursor = left,
                K::Right => *cursor = right,
                K::Home => *cursor = 0,
                K::End => *cursor = value.len(),
                K::Backspace => {
                    value.drain(left..*cursor);
                    *cursor = left
                }
                K::Delete => {
                    value.drain(*cursor..right);
                }
                _ => {}
            }
        }
    }
}
fn nextSize(size: usize) -> usize {
    PAGE_SIZES
        .into_iter()
        .find(|&n| n > size)
        .unwrap_or(PAGE_SIZES[0])
}

fn handle(s: &mut Session, k: KeyEvent, side: &mut bool) {
    if k.modifiers.contains(M::CONTROL) {
        match k.code {
            K::Char('o') => s.ask(Open),
            K::Char('k') => s.ask(Create),
            K::Char('l') => {
                *side = false;
                sqlPanel::edit(s);
                if s.form.is_some() {
                    s.ask(Recent);
                }
            }
            K::Char('q') => s.requestQuit(),
            K::Char('c') => s.run(Session::copyCells),
            K::Char('v') => s.ask(Paste),
            K::Char('f') => s.ask(Fill),
            K::Char('g') => s.ask(Blob),
            K::Char('w') => s.ask(CsvImport),
            K::Char('x') => s.ask(CsvExport),
            K::Char('a') => s.ask(CsvTable),
            K::Char('t') => s.ask(Script),
            K::Char('p') => s.ask(Plan),
            K::Char('s') => s.ask(Review),
            K::Char('d') => s.ask(Discard),
            K::Char('b') => s.ask(Settings),
            K::Char('r') => s.ask(BackupList),
            K::Char('n') => s.ask(Insert),
            K::Char('e') => s.ask(Duplicate),
            K::Char('z') => s.run(|a| a.history(false)),
            K::Char('y') => s.run(|a| a.history(true)),
            _ => {}
        }
        return;
    }
    if !*side && matches!(k.code, K::Up | K::Down | K::Left | K::Right) {
        s.extendSelection(k.modifiers.contains(M::SHIFT));
    }
    match k.code {
        K::Esc if s.anchor.is_none() && sqlPanel::visible(s) => sqlPanel::close(s),
        K::Esc => s.anchor = None,
        _ if sqlPanel::backTab(k) && sqlPanel::visible(s) => {
            *side = false;
            sqlPanel::edit(s);
        }
        K::Char('z') if s.db.is_some() => {
            s.browse(|a| a.resizePage(nextSize(a.view.size())));
        }
        K::Char('q') => s.requestQuit(),
        K::Char('o') => s.ask(Open),
        K::Char('s') if k.modifiers.contains(M::ALT) => s.run(|a| a.tab(!a.view.schema)),
        K::Char('s') => s.ask(Review),
        K::Tab | K::BackTab => *side = !*side,
        K::F(1) => s.ask(Help),
        K::F(2) if k.kind == KeyEventKind::Press => s.ask(Switch),
        K::F(3) | K::Char('/') => s.ask(Filter),
        K::F(4) => s.ask(s.cellAction()),
        K::F(5) => s.ask(Structure),
        K::F(6) if k.kind == KeyEventKind::Press => {
            *side = false;
            if sqlPanel::visible(s) {
                sqlPanel::close(s);
            } else {
                sqlPanel::edit(s);
            }
        }
        K::F(7) => s.ask(Write),
        K::F(8) => s.ask(Table),
        K::F(9) => s.ask(Column),
        K::F(10) => s.ask(Index),
        K::Enter if *side => *side = false,
        K::Up | K::Down if *side && !s.objects.is_empty() => {
            let i = s
                .objects
                .iter()
                .position(|o| o.name == s.view.table)
                .unwrap_or(0);
            let next = if k.code == K::Up {
                i.saturating_sub(1)
            } else {
                (i + 1).min(s.objects.len() - 1)
            };
            if i != next {
                s.browse(move |a| a.select(next))
            }
        }
        K::Enter => s.ask(s.cellAction()),
        K::Delete => s.ask(Delete),
        K::Insert => s.ask(Insert),
        K::PageDown | K::PageUp => s.browse(move |a| a.page(k.code == K::PageDown)),
        K::Char(' ') => s.browse(|a| a.sort(a.col)),
        K::Up => s.row = s.row.saturating_sub(1),
        K::Down => s.row = (s.row + 1).min(s.grid.rows.len().saturating_sub(1)),
        K::Left => s.col = s.col.saturating_sub(1),
        K::Right => s.col = (s.col + 1).min(s.grid.columns.len().saturating_sub(1)),
        _ => {}
    }
}
// Fast reads keep the old frame on screen, so Ratatui can send just the diff.
// For long tasks repaint the waiting screen only once, or after a resize.
fn waitForJob(
    s: &mut Session,
    pending: &mut Pending,
    mut show: impl FnMut(&str, bool) -> Result<()>,
) -> Result<()> {
    let start = Instant::now();
    let mut painted = false;
    let mut cancelled = false;
    let mut resized = false;
    let allowMoves = s.job.as_ref().is_some_and(|job| job.navigation);
    while s.poll() {
        let job = s.job.as_mut().unwrap();
        let slow = start.elapsed() >= Duration::from_millis(120);
        if slow && !painted {
            show(job.label, job.cancellable())?;
            painted = true;
        }
        let timeout = Duration::from_millis(if slow { 32 } else { 4 });
        if event::poll(timeout)? {
            match event::read()? {
                Event::Resize(_, _) => {
                    resized = true;
                    painted = false;
                    pending.clear();
                }
                Event::Key(k) if k.kind != KeyEventKind::Release && k.code == K::Esc => {
                    pending.clear();
                    cancelled = true;
                    job.cancel();
                }
                Event::Key(k) if allowMoves && !cancelled && !resized => pending.push(k),
                _ => {}
            }
        }
    }
    if s.form.is_some() || !s.error.is_empty() {
        pending.clear();
    }
    Ok(())
}

pub fn run(mut s: Session) -> Result<()> {
    ensure!(
        stdin().is_terminal() && stdout().is_terminal(),
        "TUI 需要交互式终端。SSH 请分配 PTY。"
    );
    let mut term = ratatui::try_init()?;
    let bracketed = crossterm::execute!(stdout(), event::EnableBracketedPaste).is_ok();
    let result = (|| -> Result<()> {
        let (mut side, mut cursor) = (false, 0);
        let mut pending = Pending::default();
        let mut batch = 0;
        let mut area = Rect::default();
        while !s.quit {
            if s.job.is_some() {
                waitForJob(&mut s, &mut pending, |label, cancellable| {
                    term.draw(|f| {
                        let r = f.area();
                        paint(f, r, BG);
                        f.render_widget(
                            Paragraph::new(label).centered().style(style(MINT, BG)),
                            Rect::new(0, r.height / 2, r.width, 1),
                        );
                        if cancellable && r.height >= 5 {
                            f.render_widget(
                                Paragraph::new("Esc  取消任务")
                                    .centered()
                                    .style(style(DIM, BG)),
                                Rect::new(0, r.height / 2 + 2, r.width, 1),
                            );
                        }
                        adaptColors(f, palette());
                    })?;
                    Ok(())
                })?;
            }
            if let Some(k) = pending.next() {
                handle(&mut s, k, &mut side);
                if s.job.is_some() || s.error.is_empty() {
                    continue;
                }
                pending.clear();
            }
            if let Some(f) = s.form.as_mut()
                && f.initial
            {
                cursor = f.fields.first().map_or(0, |p| p.1.len());
                f.initial = false
            }
            if batch == 0 || batch >= 32 || !event::poll(Duration::ZERO)? {
                area = term.draw(|f| draw(f, &s, side, cursor))?.area;
                batch = 0;
                if tooSmall(area) {
                    if let Event::Key(k) = event::read()?
                        && k.kind == KeyEventKind::Press
                        && k.code == K::Char('q')
                        && !s.unsaved()
                        && s.form.is_none()
                    {
                        s.requestQuit();
                    }
                    continue;
                }
            }
            let event = event::read()?;
            let previousBatch = batch;
            batch = 0;
            if let Event::Paste(text) = event {
                if let Some(form) = s.form.as_mut() {
                    if matches!(form.action, BackupList | Recent | Switch) {
                        continue;
                    }
                    if form.action == Query {
                        s.error.clear();
                    }
                    let text = if form.sql() {
                        text.replace("\r\n", "\n").replace('\r', "\n")
                    } else {
                        text
                    };
                    if let Some((_, v)) = form.fields.get_mut(form.focus) {
                        v.insert_str(cursor, &text);
                        cursor += text.len();
                    }
                } else {
                    s.clipboard = text;
                    s.ask(Paste);
                }
            } else if let Event::Key(k) = event
                && k.kind != KeyEventKind::Release
            {
                if s.form.is_some() {
                    let typing = matches!(k.code, K::Char(_) | K::Backspace)
                        && !k.modifiers.intersects(M::CONTROL | M::ALT);
                    input(&mut s, k, &mut cursor, area);
                    if typing && s.job.is_none() && s.form.is_some() {
                        batch = previousBatch + 1;
                    }
                } else {
                    let key = workspaceKey(k);
                    handle(&mut s, key, &mut side);
                    if navigation(key) && s.job.is_none() {
                        batch = previousBatch + 1;
                    }
                }
            }
        }
        Ok(())
    })();
    if bracketed {
        let _ = crossterm::execute!(stdout(), event::DisableBracketedPaste);
    }
    ratatui::restore();
    result
}
#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    #[test]
    fn directModeKeysAndMultilineCell() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = rusqlite::Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE notes(body TEXT); INSERT INTO notes VALUES ('abc');")
            .unwrap();
        let mut s = Session::new(Some(path));
        let mut cursor = 0;
        let area = Rect::new(0, 0, 48, 16);
        let mut term = Terminal::new(TestBackend::new(48, 16)).unwrap();
        for (key, mode) in [
            (K::F(2), Mode::Safe),
            (K::Char('3'), Mode::Full),
            (K::F(1), Mode::Read),
            (K::F(3), Mode::Full),
            (K::Char('1'), Mode::Read),
            (K::Char('2'), Mode::Safe),
        ] {
            handle(&mut s, KeyEvent::new(K::F(2), M::NONE), &mut false);
            term.draw(|f| draw(f, &s, false, 0)).unwrap();
            input(&mut s, KeyEvent::new(key, M::NONE), &mut cursor, area);
            assert!(s.form.is_none() && s.mode() == mode, "{}", s.error);
        }
        s.ask(Edit);
        let long = "中文".repeat(200);
        s.form.as_mut().unwrap().fields[0].1 = long.clone();
        cursor = long.len();
        for (code, mods) in [
            (K::F(2), M::NONE),
            (K::Char('n'), M::CONTROL),
            (K::Char('尾'), M::NONE),
        ] {
            input(&mut s, KeyEvent::new(code, mods), &mut cursor, area);
        }
        term.draw(|f| draw(f, &s, false, cursor)).unwrap();
        input(&mut s, KeyEvent::new(K::Enter, M::NONE), &mut cursor, area);
        while s.poll() {
            std::thread::yield_now();
        }
        assert!(s.unsaved(), "{}", s.error);
        assert_eq!(
            s.grid.rows[0][0],
            rusqlite::types::Value::Text(format!("{long}\n\n尾"))
        );
        assert_eq!(
            db.query_row("SELECT body FROM notes", [], |row| row.get::<_, String>(0))
                .unwrap(),
            "abc"
        );
    }
    #[test]
    fn inlineQueryWorkflow() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE items(id INTEGER PRIMARY KEY);
             WITH RECURSIVE nums(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM nums WHERE i<52)
             INSERT INTO items SELECT i FROM nums;",
            )
            .unwrap();
        let mut s = Session::new(Some(path));
        let mut cursor = 0;
        let mut side = true;
        let mut press = |s: &mut Session, code, modifiers| {
            let k = KeyEvent::new(code, modifiers);
            if let Some(form) = &mut s.form {
                if form.initial {
                    cursor = form.fields[0].1.len();
                    form.initial = false;
                }
                input(s, k, &mut cursor, Rect::default());
            } else {
                handle(s, workspaceKey(k), &mut side);
            }
            while s.poll() {
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        press(&mut s, K::Char('6'), M::NONE);
        assert_eq!(s.form.as_ref().unwrap().fields[0].1, s.defaultQuery());
        press(&mut s, K::Char('u'), M::CONTROL);
        for ch in "SELECT id AS result FROM items".chars() {
            press(&mut s, K::Char(ch), M::NONE);
        }
        press(&mut s, K::Enter, M::NONE);
        assert!(s.form.is_none() && sqlPanel::visible(&s), "{}", s.error);
        assert_eq!(s.grid.columns[0].name, "result");
        for (w, h) in [(48, 16), (80, 24), (120, 40)] {
            let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
            terminal.draw(|f| draw(f, &s, false, 0)).unwrap();
            let screen: String = terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|c| c.symbol())
                .collect();
            assert!(
                screen.contains("SELECT id AS result")
                    && screen.contains("result FROM items")
                    && screen.matches("result").count() >= 2,
                "{screen}"
            );
        }
        press(&mut s, K::BackTab, M::SHIFT);
        press(&mut s, K::Char('!'), M::NONE);
        press(&mut s, K::Enter, M::NONE);
        assert!(!s.error.is_empty());
        assert_eq!(s.grid.columns[0].name, "result");
        press(&mut s, K::Char('l'), M::CONTROL);
        assert_eq!(s.form.as_ref().unwrap().action, Recent);
        press(&mut s, K::Esc, M::NONE);
        assert!(s.form.as_ref().unwrap().fields[0].1.ends_with('!'));
        press(&mut s, K::BackTab, M::SHIFT);
        press(&mut s, K::PageDown, M::NONE);
        assert_eq!(s.view.page, 1);
        assert!(s.queryDraft.as_ref().unwrap().ends_with('!'));
        press(&mut s, K::Char('l'), M::CONTROL);
        press(&mut s, K::Enter, M::NONE);
        assert_eq!(s.form.as_ref().unwrap().fields[0].1, s.view.query);
        assert_eq!(s.view.page, 1);
        press(&mut s, K::F(6), M::NONE);
        assert!(!sqlPanel::visible(&s));
        assert_eq!((s.view.page, s.row, s.col), (1, 0, 0));
        assert_eq!(s.grid.columns[0].name, "id");
        assert_eq!(crate::database::display(&s.grid.rows[s.row][s.col]), "51");
        press(&mut s, K::F(6), M::NONE);
        assert_eq!(s.form.as_ref().unwrap().fields[0].1, s.defaultQuery());
        press(&mut s, K::Esc, M::NONE);
        assert!(!sqlPanel::visible(&s));
    }

    #[test]
    fn remoteEditorKeys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE items(id INTEGER)")
            .unwrap();
        let mut s = Session::new(Some(path));
        s.ask(Query);
        let mut cursor = 0;
        let mut press = |code, modifiers| {
            input(
                &mut s,
                KeyEvent::new(code, modifiers),
                &mut cursor,
                Rect::default(),
            )
        };
        press(K::Char('u'), M::CONTROL);
        for ch in "sel".chars() {
            press(K::Char(ch), M::NONE);
        }
        press(K::Char('g'), M::CONTROL);
        press(K::Char('n'), M::CONTROL);
        for ch in "123hjklnpsq".chars() {
            press(K::Char(ch), M::NONE);
        }
        assert_eq!(
            s.form.as_ref().unwrap().fields[0].1,
            "SELECT\n    123hjklnpsq"
        );
        assert!(s.job.is_none() && !s.quit);
        input(
            &mut s,
            KeyEvent::new(K::Char('t'), M::CONTROL),
            &mut cursor,
            Rect::default(),
        );
        assert_eq!(s.form.as_ref().unwrap().fields[0].1, "SELECT 123hjklnpsq");
        let mut term = Terminal::new(TestBackend::new(48, 16)).unwrap();
        term.draw(|f| {
            render(f, &s, false, cursor);
            adaptColors(f, Palette::Mono);
        })
        .unwrap();
        let buf = term.backend().buffer();
        assert!(
            buf.content
                .iter()
                .all(|c| c.fg == Color::Reset && c.bg == Color::Reset)
        );
        let symbols: String = buf.content.iter().map(|c| c.symbol()).collect();
        let symbols = symbols.replace(' ', "");
        assert!(
            symbols.contains("格式化") && symbols.contains("关闭"),
            "{symbols}"
        );
    }
}
