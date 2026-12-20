use super::*;

#[derive(Clone, Copy)]
pub(super) enum Target {
    Cell(usize, usize),
    Row(usize),
    Column(usize),
}

impl Target {
    pub(super) fn select(self, s: &mut Session) {
        match self {
            Self::Cell(row, col) => {
                if !s.selected(row, col) {
                    s.anchor = None;
                    s.row = row;
                    s.col = col;
                }
            }
            Self::Row(row) => {
                s.row = row;
                s.col = 0;
                s.anchor = s.grid.columns.len().checked_sub(1).map(|last| (row, last));
            }
            Self::Column(col) => {
                s.col = col;
                s.row = 0;
                s.anchor = s.grid.rows.len().checked_sub(1).map(|last| (last, col));
            }
        }
    }
}

pub(super) fn copy(ui: &Ui, s: &mut Session) {
    s.run(Session::copyCells);
    if s.error.is_empty() {
        ui.ctx().copy_text(s.clipboard.clone());
    }
}

fn action(ui: &mut Ui, s: &mut Session, label: &str, action: Action) {
    let mut text = RichText::new(label);
    if matches!(action, Delete | DropColumn) {
        text = text.color(RED);
    }
    if ui.button(text).clicked() {
        ui.close();
        s.ask(action);
    }
}

fn rowMenu(ui: &mut Ui, s: &mut Session) {
    if ui.button("复制整行到剪贴板").clicked() {
        Target::Row(s.row).select(s);
        copy(ui, s);
        ui.close();
    }
    if s.grid.ordinary && s.mode() != Mode::Read {
        ui.separator();
        action(ui, s, "新增行…", Insert);
        action(ui, s, "复制为新行…", Duplicate);
        if !s.grid.keyNames.is_empty() {
            action(ui, s, "删除此行…", Delete);
        }
    }
}

fn columnMenu(ui: &mut Ui, s: &mut Session) {
    let col = s.col;
    if ui.button("复制列名").clicked() {
        ui.ctx().copy_text(s.grid.columns[col].name.clone());
        ui.close();
    }
    if !s.grid.rows.is_empty() && ui.button("复制本页此列").clicked() {
        Target::Column(col).select(s);
        copy(ui, s);
        ui.close();
    }
    if s.view.schema || !s.view.query.is_empty() || s.view.table.is_empty() {
        return;
    }
    ui.separator();
    for (label, desc) in [("升序排列", false), ("降序排列", true)] {
        if ui.button(label).clicked() {
            ui.close();
            s.browse(move |a| a.sortColumn(col, desc));
            return;
        }
    }
    action(ui, s, "筛选与排序…", Filter);
    if s.grid.ordinary && s.mode() != Mode::Read {
        ui.separator();
        action(ui, s, "追加列…", Column);
        action(ui, s, "为此列创建索引…", Index);
        if s.mode() == Mode::Full {
            action(ui, s, "重命名此列…", RenameColumn);
            if !s.grid.columns[col].pk && s.grid.columns.len() > 1 {
                action(ui, s, "删除此列…", DropColumn);
            }
        }
    }
}

fn cellMenu(ui: &mut Ui, s: &mut Session) {
    let (top, left, bottom, right) = s.bounds();
    let single = top == bottom && left == right;
    let editable = s.cellAction() == Edit;
    let batch = editable
        && s.grid.columns[left..=right]
            .iter()
            .all(|c| !c.pk && !c.generated);
    if single {
        let c = &s.grid.columns[left];
        let value = &s.grid.rows[top][left];
        let large = crate::editing::largeBlob(value);
        let binary = matches!(value, rusqlite::types::Value::Blob(_));
        let writable = editable && !c.generated && (!c.pk || s.mode() == Mode::Full);
        action(ui, s, "查看详情", Inspect);
        if writable && !large {
            action(ui, s, "编辑单元格…", Edit);
        }
        if binary || large || writable {
            action(
                ui,
                s,
                if binary || large {
                    "BLOB 文件…"
                } else {
                    "导入 BLOB…"
                },
                Blob,
            );
        }
        ui.separator();
    }
    if ui
        .button(if single {
            "复制单元格"
        } else {
            "复制选区"
        })
        .clicked()
    {
        copy(ui, s);
        ui.close();
    }
    if batch {
        action(ui, s, "粘贴数据…", Paste);
        if !single {
            action(ui, s, "填充选区…", Fill);
        }
    }
    if single {
        ui.separator();
        ui.menu_button("所在行", |ui| rowMenu(ui, s));
        ui.menu_button("所在列", |ui| columnMenu(ui, s));
    }
}

pub(super) fn show(ui: &Ui, s: &mut Session, opened: Option<Target>) {
    if s.form.is_some() || s.job.is_some() {
        return;
    }
    // 整个表格共用一个弹窗，滚动后仍指向打开菜单时的对象。
    let targetId = ui.scope_id().with("gridMenu");
    let id = targetId.with(s.revision);
    if let Some(target) = opened {
        target.select(s);
        ui.data_mut(|data| data.insert_temp(targetId, target));
    } else if !Popup::is_id_open(ui.ctx(), id) {
        return;
    }
    let Some(target) = ui.data(|data| data.get_temp::<Target>(targetId)) else {
        return;
    };
    Popup::menu(&ui.response())
        .id(id)
        .at_pointer_fixed()
        .close_behavior(if opened.is_some() {
            PopupCloseBehavior::IgnoreClicks
        } else {
            PopupCloseBehavior::CloseOnClick
        })
        .open_memory(opened.map(|_| SetOpenCommand::Bool(true)))
        .show(|ui| {
            ui.set_min_width(164.);
            ui.spacing_mut().interact_size.y = 30.;
            match target {
                Target::Cell(..) => cellMenu(ui, s),
                Target::Row(_) => rowMenu(ui, s),
                Target::Column(_) => columnMenu(ui, s),
            }
        });
}
