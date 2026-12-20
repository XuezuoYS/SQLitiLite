use super::*;

pub(super) fn visible(s: &Session) -> bool {
    s.form
        .as_ref()
        .is_some_and(|f| matches!(f.action, Query | Recent))
        || s.queryDraft.is_some()
        || !s.view.query.is_empty()
}

pub(super) fn edit(s: &mut Session) {
    // A fresh editor starts with this table, not the last item in history.
    if s.db.is_some() && s.queryDraft.is_none() {
        s.queryDraft = Some(if s.view.query.is_empty() {
            s.defaultQuery()
        } else {
            s.view.query.clone()
        });
    }
    s.ask(Query);
    if s.form.is_some() {
        s.queryDraft = None;
        s.anchor = None;
    }
}

pub(super) fn close(s: &mut Session) {
    s.browse(|a| {
        a.tab(false)?;
        a.cancel();
        Ok(())
    });
}

pub(super) fn backTab(k: KeyEvent) -> bool {
    k.code == K::BackTab || (k.code == K::Tab && k.modifiers.contains(M::SHIFT))
}

pub(super) fn input(s: &mut Session, k: KeyEvent) -> bool {
    if s.form.as_ref().is_none_or(|form| form.action != Query) {
        return false;
    }
    match k.code {
        K::F(6) | K::Esc => {
            if k.kind == KeyEventKind::Press {
                close(s);
            }
        }
        _ if backTab(k) => {
            let mut form = s.form.take().unwrap();
            s.queryDraft = Some(std::mem::take(&mut form.fields[0].1));
        }
        K::PageDown | K::PageUp => s.browse(move |a| a.page(k.code == K::PageDown)),
        _ => {
            if matches!(
                k.code,
                K::Char(_) | K::Delete | K::Backspace | K::F(2..=4) | K::Tab
            ) {
                s.error.clear();
            }
            return false;
        }
    }
    true
}

pub(super) fn draw(f: &mut Frame, s: &Session, r: Rect, cursor: usize) {
    if let Some(form) = &s.form
        && form.action == Recent
    {
        let selected = form.fields[0]
            .1
            .parse::<usize>()
            .unwrap_or(1)
            .saturating_sub(1);
        let first = (selected + 1).saturating_sub(r.height as usize);
        for (i, item) in form
            .choices
            .iter()
            .enumerate()
            .skip(first)
            .take(r.height as usize)
        {
            let y = r.y + (i - first) as u16;
            let bg = if selected == i { ACTIVE } else { BG };
            paint(f, Rect::new(r.x, y, r.width, 1), bg);
            label(
                f,
                r.x,
                y,
                r.width,
                &format!(
                    "{} {}  {item}",
                    if i == selected { ">" } else { " " },
                    i + 1
                ),
                style(if selected == i { MINT } else { LIGHT }, bg),
            );
        }
        label(
            f,
            r.x,
            r.bottom(),
            r.width,
            "最近查询 · 仅载入，不执行",
            style(MINT, BAR),
        );
        return;
    }
    let editing = s.form.as_ref().filter(|form| form.action == Query);
    let sql = editing
        .map(|form| form.fields[0].1.as_str())
        .or(s.queryDraft.as_deref())
        .unwrap_or(&s.view.query);
    let (line, col) = drawSql(f, sql, r, editing.map(|_| cursor));
    let info = if editing.is_some() {
        let end = sql.floor_char_boundary(cursor.min(sql.len()));
        let (_, items) = crate::sql::suggestions(&sql[..end], &s.objects, &s.grid.columns);
        if items.is_empty() {
            format!(
                "SQL  第 {} 行  第 {} 列  ·  {} B",
                line + 1,
                col + 1,
                sql.len()
            )
        } else {
            format!("F3/^G 补全  {}", items.join("   "))
        }
    } else if sql != s.view.query {
        "SQL 草稿未运行  ·  Shift+Tab 编辑".into()
    } else {
        "查询结果  ·  Shift+Tab 编辑 SQL".into()
    };
    label(f, r.x, r.bottom(), r.width, &info, style(MINT, BG));
}

pub(super) fn footer(f: &mut Frame, s: &Session, w: u16, h: u16) {
    let (primary, secondary) = match s.form.as_ref().map(|f| f.action) {
        Some(Recent) => ("↑↓ 选择  Enter 载入  Esc 返回", "数字 1–9 选择最近查询"),
        Some(Query) => (
            "Enter 运行  ^N 换行  ^L 最近  F6/Esc 关闭",
            "^G 补全  ^T 格式化  Tab 缩进  Shift+Tab 表格",
        ),
        _ => (
            "Shift+Tab 编辑 SQL  ^L 最近  F6/Esc 关闭",
            "Tab 对象  PgUp/Dn 翻页  z 行数  Enter 查看",
        ),
    };
    label(f, 1, h - 2, w - 2, primary, style(MINT, BAR).bold());
    label(f, 1, h - 1, w - 2, secondary, style(LIGHT, BAR));
}
