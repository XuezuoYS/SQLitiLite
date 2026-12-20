use super::*;
use crate::database::{Column, Object};
use eframe::egui::text_edit::TextEditOutput;

fn editorId() -> Id {
    Id::unique("resultSql")
}

fn recentId() -> Id {
    editorId().with("recent")
}

pub(super) fn visible(s: &Session) -> bool {
    s.queryDraft.is_some() || !s.view.query.is_empty()
}

pub(super) fn open(ui: &Ui, s: &mut Session) {
    if !visible(s) {
        s.rememberQueryStart();
        s.queryDraft = Some(s.defaultQuery());
        s.error.clear();
    }
    ui.memory_mut(|m| m.request_focus(editorId()));
}

pub(super) fn openRecent(ui: &Ui) {
    Popup::open_id(ui.ctx(), recentId());
}

pub(super) fn close(ui: &Ui, s: &mut Session) {
    ui.memory_mut(|m| m.surrender_focus(editorId()));
    s.browse(Session::closeQuery);
}

fn setCursor(ui: &Ui, output: &mut TextEditOutput, cursor: text::CCursor) {
    output
        .state
        .cursor
        .set_char_range(Some(text::CCursorRange::one(cursor)));
    output.state.clone().store(ui.ctx(), output.response.id);
    output.response.request_focus();
}

fn cursorAt(sql: &str, output: &TextEditOutput) -> Option<(text::CCursor, usize)> {
    let range = output.cursor_range?;
    if !range.is_empty() {
        return None;
    }
    let cursor = range.primary;
    let pos = sql
        .char_indices()
        .nth(cursor.index.into())
        .map_or(sql.len(), |(i, _)| i);
    Some((cursor, pos))
}

pub(super) fn indent(ui: &Ui, sql: &mut String, output: &mut TextEditOutput) {
    if output.response.changed()
        && ui.input(|i| i.key_pressed(Key::Enter))
        && let Some((mut cursor, pos)) = cursorAt(sql, output)
        && let Some(before) = sql[..pos].strip_suffix('\n')
    {
        let indent = crate::sql::indent(before);
        cursor.index += indent.chars().count();
        sql.insert_str(pos, &indent);
        setCursor(ui, output, cursor);
    }
}

pub(super) fn suggest(
    ui: &mut Ui,
    sql: &mut String,
    output: &mut TextEditOutput,
    objects: &[Object],
    columns: &[Column],
) {
    let Some((mut cursor, pos)) = cursorAt(sql, output) else {
        return;
    };
    let (len, items) = crate::sql::suggestions(&sql[..pos], objects, columns);
    if items.is_empty() {
        return;
    }
    ui.label(RichText::new("F3 补全").color(MUTED));
    for (idx, item) in items.iter().enumerate() {
        if ui.button(RichText::new(item).color(ACCENT)).clicked()
            || (idx == 0 && output.response.has_focus() && ui.input(|i| i.key_pressed(Key::F3)))
        {
            cursor.index = (sql[..pos - len].chars().count() + item.chars().count()).into();
            sql.replace_range(pos - len..pos, item);
            setCursor(ui, output, cursor);
            break;
        }
    }
}

pub(super) fn format(ui: &Ui, sql: &mut String, output: &mut TextEditOutput, error: &mut String) {
    match crate::sql::formatSql(sql) {
        Ok(text) => {
            *sql = text;
            setCursor(ui, output, text::CCursor::new(sql.chars().count()));
            error.clear();
        }
        Err(e) => *error = e.to_string(),
    }
}

pub(super) fn show(ui: &mut Ui, s: &mut Session, rect: Rect) {
    let editor = rect
        .with_max_x(rect.right() - 136.)
        .with_max_y(rect.bottom() - 29.);
    fill(ui.painter(), editor, 6, SURFACE);
    let mut child = ui.new_child(UiBuilder::new().max_rect(editor.shrink(6.)));
    child.set_clip_rect(editor.shrink(2.));
    let focused =
        s.form.is_none() && !Popup::is_any_open(ui.ctx()) && ui.memory(|m| m.has_focus(editorId()));
    let runKey = focused && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
    let sql = s.queryDraft.get_or_insert_with(|| s.view.query.clone());
    let mut output = ScrollArea::vertical()
        .id_salt("resultEditor")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let mut layouter = sqlLayout;
            TextEdit::multiline(sql)
                .id(editorId())
                .code_editor()
                .font(FontId::monospace(15.))
                .layouter(&mut layouter)
                .desired_width(f32::INFINITY)
                .desired_rows(4)
                .background_color(SURFACE)
                .show(ui)
        })
        .inner;
    border(
        ui.painter(),
        editor,
        6,
        if output.response.has_focus() {
            ACCENT
        } else {
            LINE
        },
    );
    if output.response.changed() && s.form.is_none() {
        s.error.clear();
    }
    if !runKey {
        indent(ui, sql, &mut output);
    }
    let action = |i: f32| boxAt(editor.right() + 10., rect.top() + i * 32., 126., 28.);
    let run = button(ui, action(0.), "运行 Ctrl+Enter", true) || runKey;
    if button(ui, action(1.), "格式化 SQL   F4", false)
        || (focused && ui.input(|i| i.key_pressed(Key::F4)))
    {
        format(ui, sql, &mut output, &mut s.error);
    }
    let recent = ui.put(
        action(2.),
        Button::new("最近查询   Ctrl+L")
            .fill(WHITE)
            .stroke((1., LINE)),
    );
    Popup::from_response(&recent)
        .id(recentId())
        .open_memory(
            recent
                .clicked()
                .then_some(eframe::egui::SetOpenCommand::Toggle),
        )
        .show(|ui| {
            ui.set_width(320.);
            if s.recent.is_empty() {
                ui.label("本次打开后还没有成功的查询");
            } else {
                ui.label("选择后载入编辑器，按 Ctrl+Enter 运行");
                ui.separator();
                for query in &s.recent {
                    let preview = query.split_whitespace().collect::<Vec<_>>().join(" ");
                    if ui
                        .add(Button::new(preview).truncate().frame(false))
                        .clicked()
                    {
                        sql.clone_from(query);
                        setCursor(ui, &mut output, text::CCursor::new(sql.chars().count()));
                        s.error.clear();
                        ui.close();
                    }
                }
            }
        });
    let info = boxAt(editor.left(), rect.bottom() - 25., editor.width(), 25.);
    let stats = format!("{} 行 · {} B", sql.lines().count().max(1), sql.len());
    text(
        ui.painter(),
        info.left(),
        info.center().y,
        &stats,
        13.,
        MUTED,
    );
    let mut bar = ui.new_child(UiBuilder::new().max_rect(info.with_min_x(info.left() + 122.)));
    bar.set_clip_rect(bar.max_rect());
    ScrollArea::horizontal()
        .id_salt("suggestions")
        .show(&mut bar, |ui| {
            ui.horizontal(|ui| {
                suggest(ui, sql, &mut output, &s.objects, &s.grid.columns);
                if s.error.is_empty() {
                    ui.label(
                        RichText::new("单条只读查询    Esc 关闭")
                            .color(MUTED)
                            .size(13.),
                    );
                } else {
                    ui.label(
                        RichText::new(s.error.lines().next().unwrap_or_default())
                            .color(RED)
                            .size(13.),
                    )
                    .on_hover_text(&s.error);
                }
            });
        });
    if button(ui, action(3.), "查看单元格", false) {
        s.ask(Inspect);
    } else if run {
        s.runDraft();
    }
}
