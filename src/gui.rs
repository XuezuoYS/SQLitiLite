use crate::{
    database::{Mode, PAGE_SIZES, clean, preview},
    session::{Action, Session},
};
use Action::*;
use eframe::egui::{Color32 as C, *};
mod gridMenu;
const INK: C = C::from_rgb(27, 43, 57);
const MUTED: C = C::from_rgb(92, 113, 130);
const LINE: C = C::from_rgb(223, 230, 235);
const SURFACE: C = C::from_rgb(246, 248, 250);
const ACCENT: C = C::from_rgb(0, 119, 106);
const MINT: C = C::from_rgb(222, 246, 238);
const NAV: C = C::from_rgb(23, 37, 51);
const DIM: C = C::from_rgb(150, 172, 188);
const TEAL: C = C::from_rgb(98, 224, 193);
const RED: C = C::from_rgb(181, 54, 57);
const WHITE: C = C::WHITE;
fn boxAt(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(pos2(x, y), vec2(w, h))
}
fn fill(p: &Painter, r: Rect, radius: u8, c: C) {
    p.rect_filled(r, radius, c);
}
fn border(p: &Painter, r: Rect, radius: u8, c: C) {
    p.rect_stroke(r, radius, (1., c), StrokeKind::Inside);
}
fn line(p: &Painter, x: f32, y: f32, x2: f32, y2: f32, c: C) {
    p.line_segment([pos2(x, y), pos2(x2, y2)], (1., c));
}
fn heading(p: &Painter, x: f32, y: f32, t: &str, size: f32, c: C) {
    p.text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        t,
        FontId::new(size, FontFamily::Name("display".into())),
        c,
    );
}
fn text(p: &Painter, x: f32, y: f32, t: &str, size: f32, c: C) {
    p.text(
        pos2(x, y),
        Align2::LEFT_CENTER,
        t,
        FontId::proportional(size),
        c,
    );
}
fn centered(p: &Painter, r: Rect, t: &str, size: f32, c: C) {
    p.text(
        r.center(),
        Align2::CENTER_CENTER,
        t,
        FontId::proportional(size),
        c,
    );
}
fn clip(p: &Painter, r: Rect, t: &str, size: f32, c: C) {
    text(
        &p.with_clip_rect(r),
        r.left() + 1.,
        r.center().y,
        t,
        size,
        c,
    )
}
fn hit(ui: &Ui, r: Rect, name: &str) -> Response {
    ui.interact(r, ui.scope_id().with(name), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand)
}
fn button(ui: &Ui, r: Rect, t: &str, primary: bool) -> bool {
    let res = hit(ui, r, t);
    let p = ui.painter();
    fill(
        p,
        r,
        6,
        match (primary, res.hovered()) {
            (true, true) => C::from_rgb(0, 96, 85),
            (true, false) => ACCENT,
            (false, true) => MINT,
            _ => WHITE,
        },
    );
    if !primary {
        border(p, r, 6, LINE)
    }
    centered(p, r, t, 14., if primary { WHITE } else { INK });
    res.clicked()
}
fn mark(p: &Painter, x: f32, y: f32, k: f32, c: C) {
    for i in (0..3).rev() {
        let mid = pos2(x, y + k * (i as f32 - 1.) * 0.58);
        let pts = [(-1., 0.), (0., -0.48), (1., 0.), (0., 0.48)]
            .iter()
            .map(|&(a, b)| mid + vec2(a * k, b * k))
            .collect();
        p.add(Shape::convex_polygon(pts, c, (1.6, NAV)));
    }
}
fn tableIcon(p: &Painter, x: f32, y: f32, c: C) {
    border(p, boxAt(x, y - 6., 14., 13.), 2, c);
    line(p, x, y - 1.5, x + 14., y - 1.5, c);
    line(p, x + 5., y - 2., x + 5., y + 6., c);
}
fn fonts(ctx: &Context) {
    let mut f = FontDefinitions::default();
    for path in [
        "C:/Windows/Fonts/msyh.ttc",
        "C:/Windows/Fonts/simhei.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc",
        "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    ] {
        if let Ok(data) = std::fs::read(path) {
            let mut font = FontData::from_owned(data);
            if path.contains("NotoSansCJK") {
                font.index = 2
            }
            f.font_data.insert("cjk".into(), font.into());
            for family in [FontFamily::Proportional, FontFamily::Monospace] {
                f.families.get_mut(&family).unwrap().push("cjk".into())
            }
            break;
        }
    }
    let mut headings = f.families[&FontFamily::Proportional].clone();
    for (key, path) in [
        ("ui", "C:/Windows/Fonts/segoeui.ttf"),
        ("bold", "C:/Windows/Fonts/seguisb.ttf"),
        (
            "linuxBold",
            "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf",
        ),
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            f.font_data
                .insert(key.into(), FontData::from_owned(bytes).into());
            if key == "ui" {
                f.families
                    .get_mut(&FontFamily::Proportional)
                    .unwrap()
                    .insert(0, key.into())
            }
            headings.insert(0, key.into())
        }
    }
    f.families
        .insert(FontFamily::Name("display".into()), headings);
    ctx.set_fonts(f);
    ctx.set_theme(Theme::Light);
    let mut visuals = Visuals::light();
    visuals.selection.bg_fill = ACCENT;
    visuals.override_text_color = Some(INK);
    visuals.widgets.active.bg_fill = MINT;
    ctx.set_visuals(visuals);
}
pub fn run(s: Session) -> anyhow::Result<()> {
    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_inner_size([1160., 740.])
            .with_min_inner_size([860., 530.]),
        ..Default::default()
    };
    eframe::run_native(
        "SQLitiLite",
        options,
        Box::new(move |cc| {
            fonts(&cc.egui_ctx);
            Ok(Box::new(Workspace {
                s,
                find: String::new(),
                reveal: false,
            }))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"))
}
struct Workspace {
    s: Session,
    find: String,
    reveal: bool,
}
fn openFile(s: &mut Session) {
    if s.pending() != 0 {
        s.ask(Open);
        return;
    }
    if let Some(path) = rfd::FileDialog::new()
        .add_filter(
            "SQLite",
            &[
                "db", "sqlite", "sqlite3", "db3", "bak", "bak1", "bak2", "bak3", "bak4", "bak5",
                "bak6", "bak7", "bak8", "bak9",
            ],
        )
        .add_filter("全部文件", &["*"])
        .pick_file()
    {
        s.run(|a| a.open(&path))
    }
}
impl Workspace {
    fn shortcuts(&mut self, ui: &Ui) {
        let s = &mut self.s;
        if s.form.is_some() || Popup::is_any_open(ui.ctx()) {
            return;
        }
        if let Some(path) = ui.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_owned())) {
            s.run(|a| a.open(&path));
            self.find.clear()
        }
        let ctrl = ui.input(|i| i.modifiers.command);
        let key = |k| ui.input(|i| i.key_pressed(k));
        if ctrl && key(Key::K) {
            s.ask(Create);
            return;
        }
        if ctrl && key(Key::O) {
            openFile(s);
            self.find.clear();
            return;
        }
        if ui.ctx().egui_wants_keyboard_input() {
            return;
        }
        if key(Key::Escape) {
            s.anchor = None;
        }
        if ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy))) || (ctrl && key(Key::C))
        {
            gridMenu::copy(ui, s);
            return;
        }
        if ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Cut))) {
            s.ask(CsvExport);
            return;
        }
        let pasted = ui.input_mut(|i| {
            let idx = i.events.iter().position(|e| matches!(e, Event::Paste(_)))?;
            if let Event::Paste(text) = i.events.remove(idx) {
                Some(text)
            } else {
                None
            }
        });
        if let Some(text) = pasted {
            s.clipboard = text;
            s.ask(Paste);
            return;
        }
        if ctrl {
            for (k, a) in [
                (Key::F, Fill),
                (Key::G, Blob),
                (Key::W, CsvImport),
                (Key::X, CsvExport),
                (Key::A, CsvTable),
                (Key::T, Script),
                (Key::P, Plan),
                (Key::S, Review),
                (Key::N, Insert),
                (Key::E, Duplicate),
                (Key::B, Settings),
                (Key::L, Recent),
                (Key::R, BackupList),
                (Key::D, Discard),
            ] {
                if key(k) {
                    s.ask(a);
                    return;
                }
            }
            if key(Key::Q) {
                s.requestQuit()
            }
            if key(Key::Z) || key(Key::Y) {
                s.run(|a| a.history(key(Key::Y)))
            }
            return;
        }
        for (k, a) in [
            (Key::F1, Help),
            (Key::F2, Switch),
            (Key::F3, Filter),
            (Key::F4, s.cellAction()),
            (Key::F5, Structure),
            (Key::F6, Query),
            (Key::F7, Write),
            (Key::F8, Table),
            (Key::F9, Column),
            (Key::F10, Index),
            (Key::Enter, s.cellAction()),
            (Key::Delete, Delete),
        ] {
            if key(k) {
                s.ask(a);
                return;
            }
        }
        if key(Key::S) && ui.input(|i| i.modifiers.alt) {
            s.run(|a| a.tab(!a.view.schema))
        }
        if key(Key::PageDown) || key(Key::PageUp) {
            let next = key(Key::PageDown);
            s.browse(move |a| a.page(next))
        }
        if key(Key::ArrowDown) || key(Key::ArrowUp) || key(Key::ArrowLeft) || key(Key::ArrowRight) {
            s.extendSelection(ui.input(|i| i.modifiers.shift));
            s.row = (s.row + key(Key::ArrowDown) as usize)
                .saturating_sub(key(Key::ArrowUp) as usize)
                .min(s.grid.rows.len().saturating_sub(1));
            s.col = (s.col + key(Key::ArrowRight) as usize)
                .saturating_sub(key(Key::ArrowLeft) as usize)
                .min(s.grid.columns.len().saturating_sub(1));
            self.reveal = true
        }
    }
    fn side(&mut self, ui: &mut Ui, side: f32, h: f32) {
        let p = ui.painter().clone();
        let s = &mut self.s;
        fill(&p, boxAt(0., 0., side, h), 0, NAV);
        mark(&p, 30., 32., 15., TEAL);
        heading(&p, 55., 31., "SQLitiLite", 22., WHITE);
        let open = boxAt(16., 69., side - 76., 36.);
        let o = hit(ui, open, "open");
        fill(
            &p,
            open,
            6,
            if o.hovered() {
                C::from_rgb(62, 86, 102)
            } else {
                C::from_rgb(42, 60, 77)
            },
        );
        centered(&p, open, "打开数据库", 14., WHITE);
        let new = boxAt(side - 52., 69., 36., 36.);
        let add = hit(ui, new, "newDb").on_hover_text("新建数据库    Ctrl+K");
        fill(&p, new, 6, if add.hovered() { WHITE } else { TEAL });
        centered(&p, new, "＋", 20., NAV);
        if add.clicked() {
            s.ask(Create)
        }
        if o.clicked() {
            openFile(s);
            self.find.clear()
        }
        text(&p, 19., 136., "数据库对象", 13., DIM);
        text(
            &p,
            side - 48.,
            136.,
            &s.objects.len().to_string(),
            13.,
            TEAL,
        );
        let r = boxAt(16., 157., side - 32., 32.);
        fill(&p, r, 5, C::from_rgb(14, 28, 41));
        ui.visuals_mut().override_text_color = Some(WHITE);
        ui.put(
            r.shrink2(vec2(9., 5.)),
            TextEdit::singleline(&mut self.find)
                .hint_text(RichText::new("搜索表和视图").color(DIM))
                .frame(Frame::NONE)
                .font(FontId::proportional(14.)),
        );
        ui.visuals_mut().override_text_color = Some(INK);
        let mut list =
            ui.new_child(UiBuilder::new().max_rect(boxAt(9., 199., side - 18., h - 352.)));
        let mut pick = None;
        ScrollArea::vertical()
            .id_salt("tables")
            .show(&mut list, |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                for (i, obj) in s.objects.iter().enumerate() {
                    if !obj.name.to_lowercase().contains(&self.find.to_lowercase()) {
                        continue;
                    }
                    let (r, res) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 34.), Sense::click());
                    let p = p.with_clip_rect(ui.clip_rect());
                    let active = obj.name == s.view.table;
                    if active {
                        fill(&p, r, 5, C::from_rgb(23, 76, 78))
                    } else if res.hovered() {
                        fill(&p, r, 5, C::from_rgb(37, 55, 70))
                    }
                    let c = if active { TEAL } else { DIM };
                    if obj.kind == "view" {
                        p.circle_stroke(pos2(r.left() + 19., r.center().y), 6., (1., c));
                        p.circle_filled(pos2(r.left() + 19., r.center().y), 2.5, c);
                    } else {
                        tableIcon(&p, r.left() + 12., r.center().y, c);
                    }
                    clip(
                        &p,
                        r.shrink2(vec2(5., 0.)).with_min_x(r.left() + 37.),
                        &obj.name,
                        14.,
                        if active {
                            TEAL
                        } else {
                            C::from_rgb(215, 226, 234)
                        },
                    );
                    if res
                        .on_hover_text(format!("{} · {}", obj.kind, obj.name))
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .clicked()
                    {
                        pick = Some(i)
                    }
                }
            });
        if let Some(i) = pick {
            s.run(|a| a.select(i))
        }
        line(
            &p,
            16.,
            h - 144.,
            side - 16.,
            h - 144.,
            C::from_rgb(51, 71, 85),
        );
        for (y, label, a) in [
            (
                h - 115.,
                if s.hasOriginal() {
                    "返回原库"
                } else {
                    "查看备份"
                },
                BackupList,
            ),
            (h - 78., "备份设置", Settings),
            (h - 41., "快捷键帮助", Help),
        ] {
            if a == BackupList && s.backupOnly() && !s.hasOriginal() {
                continue;
            }
            let res = hit(
                ui,
                boxAt(15., y - 15., side - 30., 30.),
                if a == BackupList {
                    "sidebarBackup"
                } else {
                    label
                },
            );
            text(
                &p,
                24.,
                y,
                label,
                14.,
                if res.hovered() { TEAL } else { DIM },
            );
            text(
                &p,
                side - 64.,
                y,
                &if a == Settings {
                    format!("{} 代", s.backups)
                } else if a == BackupList {
                    "Ctrl R".into()
                } else {
                    "F1".into()
                },
                13.,
                DIM,
            );
            if res.clicked() {
                s.ask(a)
            }
        }
    }
    fn empty(&mut self, ui: &Ui, r: Rect) {
        let p = ui.painter();
        let mid = r.center() - vec2(0., 28.);
        for i in -9i32..=9 {
            for j in -3i32..=3 {
                p.circle_filled(mid + vec2(i as f32 * 18., j as f32 * 18. - 54.), 1.4, LINE);
            }
        }
        let logo = Rect::from_center_size(mid - vec2(0., 54.), vec2(78., 78.));
        fill(p, logo, 21, NAV);
        mark(p, logo.center().x, logo.center().y, 23., TEAL);
        let at = |y, w, h| Rect::from_center_size(mid + vec2(0., y), vec2(w, h));
        centered(p, at(30., 400., 44.), "本地 SQLite 数据库", 25., INK);
        centered(
            p,
            at(71., 500., 28.),
            "拖入现有文件，或从一个空数据库开始",
            15.,
            MUTED,
        );
        if button(
            ui,
            at(130., 158., 42.).translate(vec2(-85., 0.)),
            "打开文件    Ctrl+O",
            true,
        ) {
            openFile(&mut self.s)
        }
        if button(
            ui,
            at(130., 158., 42.).translate(vec2(85., 0.)),
            "新建数据库    Ctrl+K",
            false,
        ) {
            self.s.ask(Create)
        }
        if hit(ui, at(180., 160., 30.), "path").clicked() {
            self.s.ask(Open)
        }
        centered(p, at(180., 160., 30.), "输入文件路径", 14., ACCENT);
    }
    fn content(&mut self, ui: &mut Ui, x: f32, w: f32, h: f32) {
        let p = ui.painter().clone();
        let s = &mut self.s;
        let l = x + 24.;
        let end = w - 24.;
        let mode = s.mode();
        let c = match mode {
            Mode::Read => MUTED,
            Mode::Safe => ACCENT,
            Mode::Full => RED,
        };
        tableIcon(&p, l, 31., ACCENT);
        let file = boxAt(l + 25., 10., w - l - 380., 42.);
        clip(&p, file, &s.name(), 17., INK);
        if let Some(db) = &s.db {
            hit(ui, file, "pathTip").on_hover_text(db.path.display().to_string());
        }
        let m = boxAt(
            if s.backupOnly() && !s.hasOriginal() {
                end - 119.
            } else {
                end - 250.
            },
            14.,
            119.,
            34.,
        );
        fill(
            &p,
            m,
            7,
            if mode == Mode::Full {
                C::from_rgb(255, 234, 232)
            } else {
                SURFACE
            },
        );
        p.circle_filled(pos2(m.left() + 13., 31.), 3.5, c);
        if s.backupOnly() {
            centered(&p, m, "备份只读", 14., ACCENT);
            if s.hasOriginal() && button(ui, boxAt(end - 119., 14., 119., 34.), "返回原库", true)
            {
                s.ask(BackupList);
                return;
            }
        } else {
            centered(&p, m, mode.label(), 14., c);
            let x0 = m.right() - 16.;
            line(&p, x0 - 4., 30., x0, 34., c);
            line(&p, x0, 34., x0 + 4., 30., c);
            if hit(ui, m, "mode").clicked() {
                s.ask(Switch)
            }
            if button(
                ui,
                boxAt(end - 119., 14., 119., 34.),
                &format!("保存修改  {}", s.pending()),
                s.pending() > 0,
            ) {
                s.ask(Review)
            }
        }
        line(&p, x, 62., w, 62., LINE);
        let title = if !s.view.query.is_empty() {
            "查询结果"
        } else if s.view.table.is_empty() {
            "空数据库"
        } else {
            &s.view.table
        };
        heading(
            &p.with_clip_rect(boxAt(l, 74., end - l - 310., 44.)),
            l,
            94.,
            title,
            24.,
            INK,
        );
        if !s.view.query.is_empty()
            && s.queryDraft
                .as_ref()
                .is_some_and(|sql| sql != &s.view.query)
        {
            text(&p, l + 116., 94., "SQL 已修改，尚未运行", 14., MUTED);
        }
        for (i, (t, a)) in [
            ("新建表", Table),
            ("追加列", Column),
            ("索引", Index),
            ("SQL 查询", Query),
        ]
        .into_iter()
        .enumerate()
        {
            if s.backupOnly() && a != Query {
                continue;
            }
            if button(
                ui,
                boxAt(end - 301. + i as f32 * 76., 79., 72., 32.),
                t,
                false,
            ) {
                s.ask(a)
            }
        }
        for (i, t) in ["数据", "结构"].iter().enumerate() {
            let r = boxAt(l + i as f32 * 64., 121., 52., 39.);
            let active = s.view.query.is_empty() && s.view.schema == (i == 1);
            centered(&p, r, t, 15., if active { ACCENT } else { MUTED });
            if active {
                fill(&p, boxAt(r.left(), 157., 52., 3.), 1, ACCENT)
            }
            if hit(ui, r, t).clicked() {
                s.run(|a| a.tab(i == 1))
            }
        }
        if button(
            ui,
            boxAt(l + 138., 124., 90., 29.),
            if mode == Mode::Full {
                "管理结构"
            } else {
                "结构定义"
            },
            false,
        ) {
            s.ask(Structure)
        }
        if mode == Mode::Full && button(ui, boxAt(l + 237., 124., 88., 29.), "写入 SQL", false) {
            s.ask(Write)
        }
        let toolsX = l + if mode == Mode::Full { 334. } else { 237. };
        ui.scope_builder(
            UiBuilder::new().max_rect(boxAt(toolsX, 124., 100., 30.)),
            |ui| {
                ui.spacing_mut().button_padding = vec2(16., 6.);
                let idle = &mut ui.visuals_mut().widgets.inactive;
                idle.weak_bg_fill = WHITE;
                idle.bg_stroke = Stroke::new(1., LINE);
                idle.corner_radius = 6.into();
                ui.menu_button(RichText::new("更多操作").color(INK).size(14.), |ui| {
                    if ui.button("复制选区    Ctrl+C").clicked() {
                        gridMenu::copy(ui, s);
                        ui.close();
                    }
                    for (title, action) in [
                        ("粘贴数据    Ctrl+V", Paste),
                        ("填充选区    Ctrl+F", Fill),
                        ("BLOB 文件    Ctrl+G", Blob),
                        ("导入 CSV    Ctrl+W", CsvImport),
                        ("导出本页    Ctrl+X", CsvExport),
                        ("导出全表    Ctrl+A", CsvTable),
                        ("执行计划    Ctrl+P", Plan),
                        ("写入脚本    Ctrl+T", Script),
                    ] {
                        if (action == Script && mode != Mode::Full)
                            || (matches!(action, Paste | Fill | CsvImport) && mode == Mode::Read)
                        {
                            continue;
                        }
                        if ui.button(title).clicked() {
                            s.ask(action);
                            ui.close();
                        }
                    }
                });
            },
        );
        if s.objects.is_empty() && s.view.query.is_empty() && s.pending() == 0 {
            let mid = pos2((l + end) / 2., (h + 120.) / 2.);
            centered(
                &p,
                Rect::from_center_size(mid - vec2(0., 38.), vec2(320., 32.)),
                "还没有数据表",
                21.,
                INK,
            );
            if s.backupOnly() {
                return;
            }
            let (label, action) = if mode == Mode::Read {
                ("切换编辑模式    F2", Switch)
            } else {
                ("创建第一张表    F8", Table)
            };
            if button(
                ui,
                Rect::from_center_size(mid + vec2(0., 16.), vec2(190., 42.)),
                label,
                true,
            ) {
                s.ask(action)
            }
            return;
        }
        for (i, t) in ["撤销", "重做", "放弃"].iter().enumerate() {
            if s.backupOnly() {
                break;
            }
            let r = boxAt(end - 156. + i as f32 * 52., 122., 52., 36.);
            let res = hit(ui, r, t);
            centered(&p, r, t, 14., if res.hovered() { ACCENT } else { MUTED });
            if res.clicked() {
                match i {
                    2 => s.ask(Discard),
                    _ => s.run(|a| a.history(i == 1)),
                }
            }
        }
        line(&p, l, 160., end, 160., LINE);
        let gridTop = if !s.view.query.is_empty() {
            let height = (h * 0.18).clamp(96., 186.);
            queryEditor(ui, s, boxAt(l, 172., end - l, height));
            if s.job.is_some() {
                return;
            }
            184. + height
        } else {
            let canCopy = mode != Mode::Read && s.grid.ordinary && !s.grid.rows.is_empty();
            let reserved = if canCopy { 338. } else { 259. };
            let filter = boxAt(l, 175., (end - l - reserved).min(345.), 34.);
            fill(&p, filter, 6, SURFACE);
            border(&p, filter, 6, LINE);
            p.circle_stroke(pos2(l + 16., 190.), 5., (1.5, MUTED));
            line(&p, l + 20., 194., l + 25., 199., MUTED);
            let summary = s.view.summary();
            clip(
                &p,
                filter.with_min_x(l + 34.),
                if summary.is_empty() {
                    "筛选当前表    F3"
                } else {
                    &summary
                },
                14.,
                MUTED,
            );
            if hit(ui, filter, "filter").clicked() {
                s.ask(Filter)
            }
            if s.backupOnly()
                && button(
                    ui,
                    boxAt(end - 114., 175., 114., 34.),
                    "导出本页 CSV",
                    false,
                )
            {
                s.ask(CsvExport);
            }
            if canCopy && button(ui, boxAt(end - 310., 175., 73., 34.), "复制行", false) {
                s.ask(Duplicate)
            }
            for (i, (t, a)) in [
                ("＋ 新增", Insert),
                (
                    if s.cellAction() == Inspect {
                        "查看"
                    } else {
                        "编辑"
                    },
                    s.cellAction(),
                ),
                ("删除", Delete),
            ]
            .into_iter()
            .enumerate()
            {
                if s.backupOnly() && a != Inspect {
                    continue;
                }
                if button(
                    ui,
                    boxAt(
                        if s.backupOnly() {
                            end - 195.
                        } else {
                            end - 231. + i as f32 * 79.
                        },
                        175.,
                        73.,
                        34.,
                    ),
                    t,
                    false,
                ) {
                    s.ask(a)
                }
            }
            224.
        };
        let gridRect = boxAt(l, gridTop, end - l, h - gridTop - 92.);
        border(&p, gridRect, 6, LINE);
        let mut gridUi = ui.new_child(UiBuilder::new().max_rect(gridRect.shrink(1.)));
        gridUi.set_clip_rect(gridRect.shrink(1.));
        let mut sort = None;
        let mut menu = None;
        let mut selectedRow = None;
        let mut edit = false;
        let reveal = self.reveal;
        self.reveal = false;
        let visible = gridRect.width() - 61.;
        let space = gridRect.height() - 46.;
        let rowH = space / (space / 36.).floor().max(1.);
        let mut widths: Vec<f32> = s
            .grid
            .columns
            .iter()
            .enumerate()
            .map(|(i, c)| {
                let n = s
                    .grid
                    .rows
                    .iter()
                    .take(30)
                    .map(|r| unicode_width::UnicodeWidthStr::width(preview(&r[i]).as_ref()))
                    .max()
                    .unwrap_or(0)
                    .max(unicode_width::UnicodeWidthStr::width(c.name.as_str()) + 3);
                (n as f32 * 8. + 30.).clamp(92., 300.)
            })
            .collect();
        let extra = (visible - widths.iter().sum::<f32>()).max(0.) / widths.len().max(1) as f32;
        for width in &mut widths {
            *width += extra
        }
        let total = widths.iter().sum::<f32>() + 50.;
        ScrollArea::both()
            .id_salt(s.revision)
            .auto_shrink([false, false])
            .show_viewport(&mut gridUi, |ui, view| {
                let start = ui.cursor().min;
                ui.set_min_size(vec2(total, 43. + s.grid.rows.len() as f32 * rowH));
                let p = ui.painter().clone();
                for (i, row) in s.grid.rows.iter().enumerate() {
                    let y = start.y + 43. + i as f32 * rowH;
                    let r = boxAt(start.x, y, total, rowH);
                    if !p.clip_rect().intersects(r) && !(reveal && i == s.row) {
                        continue;
                    }
                    if i == s.row {
                        fill(&p, r, 0, C::from_rgb(238, 249, 246))
                    } else if i % 2 == 1 {
                        fill(&p, r, 0, C::from_rgb(250, 251, 252))
                    }
                    let number = boxAt(start.x, y, 50., rowH);
                    let response = ui
                        .interact(number, Id::unique(("row", i)), Sense::click())
                        .on_hover_cursor(CursorIcon::PointingHand)
                        .on_hover_text("单击选中整行，右键或长按管理行");
                    if response.secondary_clicked() {
                        menu = Some(gridMenu::Target::Row(i));
                    } else if response.clicked() {
                        selectedRow = Some(gridMenu::Target::Row(i));
                    }
                    centered(
                        &p,
                        number,
                        &format!("{}{}", s.rowMark(i), s.view.offset() + i + 1),
                        13.,
                        MUTED,
                    );
                    let mut x = start.x + 50.;
                    for (j, v) in row.iter().enumerate() {
                        let r = boxAt(x, y, widths[j], rowH);
                        let res = ui.interact(r, Id::unique(("cell", i, j)), Sense::click());
                        if res.secondary_clicked() {
                            menu = Some(gridMenu::Target::Cell(i, j));
                        }
                        if res.clicked() {
                            if ui.input(|i| i.modifiers.shift) {
                                s.anchor.get_or_insert((s.row, s.col));
                            } else {
                                s.anchor = None;
                            }
                            s.row = i;
                            s.col = j
                        }
                        if res.double_clicked() {
                            edit = true
                        }
                        if s.anchor.is_some() && s.selected(i, j) {
                            fill(&p, r, 0, C::from_rgb(194, 237, 228));
                        }
                        if i == s.row && j == s.col {
                            fill(&p, r, 0, MINT);
                            border(&p, r, 1, ACCENT);
                            if reveal {
                                ui.scroll_to_rect(r.expand2(vec2(0., 44.)), None)
                            }
                        }
                        let value = preview(v);
                        clip(
                            &p,
                            r.shrink2(vec2(11., 0.)),
                            &clean(&value),
                            14.,
                            if matches!(v, rusqlite::types::Value::Null) {
                                MUTED
                            } else {
                                INK
                            },
                        );
                        if value.len() > 14 {
                            res.on_hover_text(value.chars().take(800).collect::<String>());
                        }
                        x += widths[j]
                    }
                    line(&p, r.left(), r.bottom(), r.right(), r.bottom(), LINE);
                }
                let y = start.y + view.min.y;
                fill(&p, boxAt(start.x, y, total, 43.), 0, SURFACE);
                centered(&p, boxAt(start.x, y, 50., 43.), "#", 13., MUTED);
                let mut x = start.x + 50.;
                for (j, c) in s.grid.columns.iter().enumerate() {
                    let r = boxAt(x, y, widths[j], 43.);
                    let key = if c.pk { "  PK" } else { "" };
                    let order = s.view.marker(&c.name);
                    clip(
                        &p,
                        r.shrink2(vec2(10., 0.)),
                        &format!("{}{key}{order}", c.name),
                        14.,
                        if c.pk { ACCENT } else { INK },
                    );
                    line(&p, x, y + 12., x, y + 31., LINE);
                    let res = hit(ui, r, &format!("sort{j}"))
                        .on_hover_text(format!("{}  {}\n右键或长按管理列", c.name, c.kind));
                    if res.secondary_clicked() {
                        menu = Some(gridMenu::Target::Column(j));
                    } else if res.clicked() {
                        sort = Some(j)
                    }
                    x += widths[j]
                }
                line(&p, start.x, y + 43., start.x + total, y + 43., LINE);
            });
        if let Some(row) = selectedRow {
            row.select(s);
        }
        gridMenu::show(&gridUi, s, menu);
        if let Some(i) = sort {
            s.browse(move |a| a.sort(i))
        }
        if edit {
            s.ask(s.cellAction())
        }
        if s.grid.rows.is_empty() {
            centered(&p, gridRect, "暂无数据", 16., MUTED)
        }
        let y = h - 61.;
        let label = s.pageLabel();
        let labelWidth = p
            .layout_no_wrap(label.clone(), FontId::proportional(14.), INK)
            .size()
            .x
            .max(92.)
            + 16.;
        let prev = end - 136. - labelWidth;
        clip(
            &p,
            boxAt(l, y - 15., prev - l - 144., 30.),
            &format!("共 {} 行    ·    {} 列", s.grid.total, s.grid.columns.len()),
            14.,
            MUTED,
        );
        let mut size = s.view.size();
        ui.scope_builder(
            UiBuilder::new().max_rect(boxAt(prev - 132., y - 13., 122., 30.)),
            |ui| {
                ui.spacing_mut().interact_size.y = 26.;
                pageSizePicker(ui, &mut size);
            },
        );
        if size != s.view.size() {
            self.reveal = true;
            s.browse(move |a| a.resizePage(size));
            return;
        }
        if button(ui, boxAt(prev, y - 15., 68., 30.), "上一页", false) && s.view.page > 0 {
            s.browse(|a| a.page(false))
        }
        centered(
            &p,
            boxAt(prev + 68., y - 15., labelWidth, 30.),
            &label,
            14.,
            INK,
        );
        if button(ui, boxAt(end - 68., y - 15., 68., 30.), "下一页", false) && s.grid.more {
            s.browse(|a| a.page(true))
        }
    }
}

fn pageSizePicker(ui: &mut Ui, size: &mut usize) {
    ComboBox::from_id_salt("pageSize")
        .width(116.)
        .selected_text(format!("每页 {size} 行"))
        .show_ui(ui, |ui| {
            for n in PAGE_SIZES {
                ui.selectable_value(size, n, format!("每页 {n} 行"));
            }
        });
}

fn queryEditor(ui: &mut Ui, s: &mut Session, rect: Rect) {
    let editor = rect.with_max_x(rect.right() - 130.);
    fill(ui.painter(), editor, 6, SURFACE);
    let mut child = ui.new_child(UiBuilder::new().max_rect(editor.shrink(6.)));
    child.set_clip_rect(editor.shrink(2.));
    let id = ui.scope_id().with("resultSql");
    let runKey = s.form.is_none()
        && ui.memory(|m| m.has_focus(id))
        && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::Enter));
    let sql = s.queryDraft.get_or_insert_with(|| s.view.query.clone());
    let response = ScrollArea::vertical()
        .id_salt("resultEditor")
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            let mut layouter = sqlLayout;
            ui.add(
                TextEdit::multiline(sql)
                    .id(id)
                    .code_editor()
                    .layouter(&mut layouter)
                    .desired_width(f32::INFINITY)
                    .desired_rows(3)
                    .background_color(SURFACE),
            )
        })
        .inner;
    border(
        ui.painter(),
        editor,
        6,
        if response.has_focus() { ACCENT } else { LINE },
    );
    let action = |i: f32| boxAt(editor.right() + 10., rect.top() + i * 33., 120., 29.);
    if button(ui, action(0.), "运行 Ctrl+Enter", true) || runKey {
        s.runDraft();
    } else if button(ui, action(1.), "格式化 SQL", false)
        || (response.has_focus() && ui.input(|i| i.key_pressed(Key::F4)))
    {
        s.run(|a| {
            a.queryDraft = Some(crate::sql::formatSql(
                a.queryDraft.as_deref().unwrap_or_default(),
            )?);
            Ok(())
        });
    } else if button(ui, action(2.), "查看单元格", false) {
        s.ask(Inspect);
    }
}

fn sqlLayout(ui: &Ui, buffer: &dyn TextBuffer, width: f32) -> std::sync::Arc<Galley> {
    use crate::sql::Tone::*;
    let mut job = text::LayoutJob::default();
    job.wrap.max_width = width;
    for (part, tone) in crate::sql::tokens(buffer.as_str()) {
        let color = match tone {
            Keyword => C::from_rgb(79, 64, 177),
            String => ACCENT,
            Number => C::from_rgb(177, 79, 21),
            Comment => MUTED,
            Name => C::from_rgb(26, 101, 155),
            Plain => INK,
        };
        let mut format = TextFormat::simple(FontId::monospace(15.), color);
        format.line_height = Some(21.);
        job.append(part, 0., format);
    }
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

fn designer(ui: &mut Ui, f: &mut crate::session::Form) {
    let mut remove = None;
    ui.horizontal(|ui| {
        ui.label(RichText::new("字段设计").color(INK).strong());
        if ui.button("＋ 添加列").clicked() {
            f.designerColumn(true);
        }
    });
    ui.add_space(6.);
    for (i, pair) in f.fields[3..].as_chunks_mut::<2>().0.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(
                TextEdit::singleline(&mut pair[0].1)
                    .hint_text("列名")
                    .desired_width(228.)
                    .margin(6)
                    .background_color(SURFACE),
            );
            ComboBox::from_id_salt(("type", i))
                .width(136.)
                .selected_text(&pair[1].1)
                .show_ui(ui, |ui| {
                    for ty in ["TEXT", "INTEGER", "REAL", "BLOB", "NUMERIC"] {
                        ui.selectable_value(&mut pair[1].1, ty.into(), ty);
                    }
                });
            if ui.button(RichText::new("移除").color(RED)).clicked() {
                remove = Some(i);
            }
        });
    }
    if let Some(i) = remove {
        f.focus = 3 + i * 2;
        f.designerColumn(false);
    }
}

fn dialog(ctx: &Context, s: &mut Session) {
    let Some(f) = s.form.as_mut() else { return };
    let plainEnter = matches!(
        f.action,
        Switch
            | Blob
            | BlobImport
            | BlobExport
            | ExportConfirm
            | CsvImport
            | CsvExport
            | CsvTable
            | CsvPreview
            | DropDependencies
            | Fill
            | Settings
            | Filter
            | Open
            | Create
            | CreateConfirm
            | Recent
            | Help
            | Inspect
            | Review
            | Confirm
            | Structure
            | BackupList
    );
    let keyboardSubmit = !f.initial
        && ctx.input(|i| {
            i.events.iter().any(|e| {
            matches!(e, Event::Key {key: Key::Enter, pressed: true, repeat: false, modifiers, ..}
                    if plainEnter || modifiers.command)
        })
        });
    let mut submit = false;
    let mut recent =
        f.action == Query && ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::L));
    let mut cancel = false;
    let result = Modal::new(Id::unique(("form", f.action as u8)))
        .frame(Frame::new().fill(WHITE).inner_margin(24).corner_radius(12))
        .show(ctx, |ui| {
            let sql = f.sql();
            let width = if sql {
                (ctx.content_rect().width() - 96.).clamp(470., 680.)
            } else {
                470.
            };
            ui.set_width(width);
            ui.label(RichText::new(&f.title).size(21.).strong());
            ui.add_space(12.);
            ScrollArea::vertical()
                .max_height((ctx.content_rect().height()-200.).clamp(165.,570.))
                .show(ui, |ui| {
                    if matches!(f.action, Structure | Blob) {
                        Frame::new()
                            .fill(SURFACE)
                            .corner_radius(7)
                            .inner_margin(12)
                            .show(ui, |ui| {
                                ui.set_width(433.);
                                let note = RichText::new(&f.note).monospace().color(INK);
                                if f.action == Blob {
                                    ScrollArea::vertical().id_salt(("hex", f.offset, f.blobLines))
                                        .max_height((ctx.content_rect().height() - 410.).max(90.))
                                        .show(ui, |ui| { ui.label(note.size(12.)); });
                                } else {
                                    ui.label(note.size(14.));
                                }
                            });
                        if f.action == Blob {
                            ui.horizontal(|ui| {
                                let mut lines = f.blobLines;
                                pageSizePicker(ui, &mut lines);
                                if lines != f.blobLines {
                                    f.resizeBlob(lines, 16);
                                }
                                if ui.button("上一页").clicked() {
                                    f.blobPage(false, 16);
                                }
                                if ui.button("下一页").clicked() {
                                    f.blobPage(true, 16);
                                }
                            });
                        }
                    } else if f.action != Switch {
                        ui.label(RichText::new(&f.note).color(MUTED).size(14.));
                    }
                    ui.add_space(10.);
                    for (i, (k, v)) in f.fields.iter_mut().enumerate() {
                        if f.action == Table && i >= 3 {
                            break;
                        }
                        if !f.choices.is_empty() {
                            for (idx, item) in f.choices.iter().enumerate() {
                                let num = (idx + 1).to_string();
                                let (r, res) =
                                    ui.allocate_exact_size(vec2(458., 36.), Sense::click());
                                if res.clicked()
                                    || ui.input(|i| {
                                        i.events
                                            .iter()
                                            .any(|e| matches!(e,Event::Text(t) if t==&num))
                                    })
                                {
                                    *v = num.clone()
                                }
                                let active = v == &num;
                                let c = if f.action == Structure && idx >= 2 {
                                    RED
                                } else {
                                    ACCENT
                                };
                                let p = ui.painter();
                                fill(
                                    p,
                                    r,
                                    6,
                                    if active || res.hovered() {
                                        SURFACE
                                    } else {
                                        WHITE
                                    },
                                );
                                border(p, r, 6, if active { c } else { LINE });
                                text(p, r.left() + 14., r.center().y, &num, 14., MUTED);
                                clip(
                                    p,
                                    r.with_min_x(r.left() + 43.),
                                    item,
                                    15.,
                                    if active { c } else { INK },
                                );
                                res.on_hover_cursor(CursorIcon::PointingHand);
                            }
                            continue;
                        }
                        ui.label(RichText::new(&*k).size(14.));
                        if f.action == Settings {
                            ui.add_space(6.);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 7.;
                                for n in 1..=9 {
                                    let num = n.to_string();
                                    let (rect, res) =
                                        ui.allocate_exact_size(vec2(44., 38.), Sense::click());
                                    if res.clicked()
                                        || ui.input(|i| {
                                            i.events
                                                .iter()
                                                .any(|e| matches!(e,Event::Text(t) if t==&num))
                                        })
                                    {
                                        *v = num.clone();
                                    }
                                    let active = v == &num;
                                    let p = ui.painter();
                                    fill(
                                        p,
                                        rect,
                                        6,
                                        if active {
                                            ACCENT
                                        } else if res.hovered() {
                                            MINT
                                        } else {
                                            SURFACE
                                        },
                                    );
                                    centered(p, rect, &num, 16., if active { WHITE } else { INK });
                                    res.on_hover_cursor(CursorIcon::PointingHand);
                                }
                            });
                        } else if f.action == Switch {
                            for (key, label, hint) in [
                                ("1", "只读", "浏览、筛选和查询，禁止保存"),
                                ("2", "安全编辑", "编辑数据，受限地新增表、列和索引"),
                                ("3", "完全放行", "允许破坏性 SQL，保存前仍需两次确认"),
                            ] {
                                let (r, res) =
                                    ui.allocate_exact_size(vec2(458., 58.), Sense::click());
                                if res.clicked()
                                    || ui.input(|i| {
                                        i.key_pressed(match key {
                                            "1" => Key::Num1,
                                            "2" => Key::Num2,
                                            _ => Key::Num3,
                                        })
                                    })
                                {
                                    *v = key.into()
                                }
                                let active = v == key;
                                let p = ui.painter();
                                let c = if key == "3" { RED } else { ACCENT };
                                fill(
                                    p,
                                    r,
                                    7,
                                    if active || res.hovered() {
                                        SURFACE
                                    } else {
                                        WHITE
                                    },
                                );
                                border(p, r, 7, if active { c } else { LINE });
                                let center = pos2(r.left() + 20., r.center().y);
                                p.circle_stroke(center, 7., (1., if active { c } else { MUTED }));
                                if active {
                                    p.circle_filled(center, 4., c);
                                }
                                text(
                                    p,
                                    r.left() + 39.,
                                    r.top() + 17.,
                                    label,
                                    15.,
                                    if active { c } else { INK },
                                );
                                text(p, r.left() + 39., r.top() + 39., hint, 13., MUTED);
                                res.on_hover_cursor(CursorIcon::PointingHand);
                                ui.add_space(4.);
                            }
                        } else {
                            if f.action==CsvTable && i>0{
                                ui.horizontal(|ui|{
                                    let labels=if i==1{["全表","当前筛选和排序"]}else{["磁盘数据","含暂存预览"]};
                                    for (j,label) in labels.iter().enumerate(){ui.radio_value(v,(j+1).to_string(),*label);}
                                });
                                continue;
                            }
                            if matches!(f.action,Index | Column) && i>0{
                                let options:Vec<&str>=match (f.action,i){
                                    (Index,1)=>s.grid.columns.iter().enumerate().filter(|(idx,_)|*idx!=s.col).map(|(_,c)|c.name.as_str()).collect(),
                                    (Index,_)=>vec!["0","1"],
                                    (Column,1)=>vec!["INTEGER","REAL","TEXT","BLOB","NUMERIC"],
                                    _=>s.objects.iter().filter(|o|o.kind=="table").map(|o|o.name.as_str()).collect(),
                                };
                                ComboBox::from_id_salt(("schema",i)).width(442.).selected_text(if v.is_empty(){"无"}else{v.as_str()}).show_ui(ui,|ui|{
                                    if (f.action==Index && i==1)||(f.action==Column && i==2){ui.selectable_value(v,String::new(),"无");}
                                    for option in options{ui.selectable_value(v,option.to_owned(),option);}
                                });
                                ui.add_space(8.);
                                continue;
                            }
                            let multiline = matches!(f.action, Paste | Edit) || v.contains('\n');
                            let mut layouter = sqlLayout;
                            let widget = if sql {
                                TextEdit::multiline(v)
                                    .desired_rows(11)
                                    .layouter(&mut layouter)
                                    .code_editor()
                                    .font(FontId::monospace(15.))
                                    .background_color(SURFACE)
                            } else if multiline {
                                TextEdit::multiline(v)
                                    .desired_rows(5)
                                    .font(FontId::proportional(16.))
                            } else {
                                TextEdit::singleline(v).font(FontId::proportional(16.))
                            };
                            let mut output = widget
                                .background_color(SURFACE)
                                .margin(if sql { 10 } else { 7 })
                                .desired_width(width - 20.)
                                .show(ui);
                            let res = output.response;
                            if sql
                                && res.changed()
                                && !keyboardSubmit
                                && ui.input(|i| i.key_pressed(Key::Enter))
                                && let Some(range) = output.cursor_range
                            {
                                let mut cursor = range.primary;
                                let pos = v
                                    .char_indices()
                                    .nth(cursor.index.into())
                                    .map_or(v.len(), |(i, _)| i);
                                if let Some(before) = v[..pos].strip_suffix('\n') {
                                    let indent = crate::sql::indent(before);
                                    cursor.index += indent.chars().count();
                                    v.insert_str(pos, &indent);
                                    output
                                        .state
                                        .cursor
                                        .set_char_range(Some(text::CCursorRange::one(cursor)));
                                    output.state.clone().store(ui.ctx(), res.id);
                                }
                            }
                            if f.initial && i == 0 {
                                res.request_focus()
                            }
                            if sql && let Some(range)=output.cursor_range && range.is_empty(){
                                let mut cursor=range.primary;
                                let pos=v.char_indices().nth(cursor.index.into()).map_or(v.len(),|(i,_)|i);
                                let (len,items)=crate::sql::suggestions(&v[..pos],&s.objects,&s.grid.columns);
                                if !items.is_empty(){
                                    ui.horizontal_wrapped(|ui|{
                                        ui.label(RichText::new("F3 补全").color(MUTED));
                                        for (idx,item) in items.iter().enumerate(){
                                            if ui.button(RichText::new(item).color(ACCENT)).clicked() || (idx==0 && ui.input(|i|i.key_pressed(Key::F3))){
                                                cursor.index=v[..pos-len].chars().count().into();
                                                cursor.index+=item.chars().count();
                                                v.replace_range(pos-len..pos,item);
                                                output.state.cursor.set_char_range(Some(text::CCursorRange::one(cursor)));
                                                output.state.clone().store(ui.ctx(),res.id);
                                                res.request_focus();
                                                break;
                                            }
                                        }
                                    });
                                }
                            }
                            if sql || f.action == Insert {
                                border(
                                    ui.painter(),
                                    res.rect,
                                    4,
                                    if res.has_focus() { ACCENT } else { LINE },
                                );
                            }
                            if sql && (ui.button("格式化 SQL    F4").clicked() || ui.input(|i| i.key_pressed(Key::F4))){
                                match crate::sql::formatSql(v){
                                    Ok(text)=>{
                                        *v=text;
                                        let cursor=text::CCursor::new(v.chars().count());
                                        output.state.cursor.set_char_range(Some(text::CCursorRange::one(cursor)));
                                        output.state.clone().store(ui.ctx(),res.id);
                                        res.request_focus();
                                        s.error.clear();
                                    }
                                    Err(e)=>s.error=e.to_string(),
                                }
                            }
                            if sql || f.action==Paste {
                                ui.label(
                                    RichText::new(format!("{} 行    ·    {} B          Ctrl+Enter 提交    ·    Esc 取消",v.lines().count().max(1),v.len()))
                                        .color(MUTED)
                                        .size(13.),
                                );
                            }
                            if f.action == Create
                                && ui.button("选择保存位置…").clicked()
                                && let Some(path) =
                                    rfd::FileDialog::new().set_file_name("notes.db").save_file()
                            {
                                *v = path.display().to_string();
                            }
                            if i==0 && matches!(f.action, BlobImport | BlobExport | CsvImport | CsvExport | CsvTable)
                                && ui.button("选择文件…").clicked()
                            {
                                let dialog = rfd::FileDialog::new();
                                let path = if matches!(f.action,BlobImport|CsvImport) {
                                    dialog.pick_file()
                                } else {
                                    dialog.save_file()
                                };
                                if let Some(p) = path {
                                    *v = p.display().to_string();
                                }
                            }
                        }
                        ui.add_space(8.);
                    }
                    if f.action == Table {
                        designer(ui, f);
                    }
                    f.initial = false;
                    if !s.error.is_empty() {
                        ui.colored_label(RED, &s.error);
                    }
                });
            ui.add_space(14.);
            ui.horizontal(|ui| {
                let danger = matches!(
                    f.action,
                    Quit | Discard
                        | Delete
                        | Confirm
                        | DropTable
                        | DropColumn
                        | DropDependencies
                        | DropIndex
                );
                submit = ui
                    .add_sized(
                        [135., 36.],
                        Button::new(RichText::new(f.accept()).color(WHITE).size(15.))
                            .fill(if danger { RED } else { ACCENT }),
                    )
                    .clicked();
                cancel = !f.closeOnly() && ui
                    .add_sized([84., 36.], Button::new(RichText::new("取消").size(15.)))
                    .clicked();
                if f.action == Query {
                    recent |= ui.add_sized([120., 36.], Button::new("最近查询")).clicked();
                }
            });
        });
    if cancel || result.should_close() {
        s.cancel()
    } else if recent {
        s.ask(Recent)
    } else if submit || keyboardSubmit {
        s.submitInteractive()
    }
}
impl eframe::App for Workspace {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        self.render(ui)
    }
}
impl Workspace {
    fn render(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if self.s.poll() {
            if ctx.input(|i| i.viewport().close_requested()) {
                ctx.send_viewport_cmd(ViewportCommand::CancelClose)
            }
            let job = self.s.job.as_mut().unwrap();
            let area = ctx.content_rect();
            fill(ui.painter(), area, 0, SURFACE);
            centered(ui.painter(), area, job.label, 19., INK);
            let r = Rect::from_center_size(area.center() + vec2(0., 56.), vec2(160., 36.));
            if job.cancellable()
                && (button(ui, r, "取消任务   Esc", false)
                    || ctx.input(|i| i.key_pressed(Key::Escape)))
            {
                job.cancel()
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(32));
            return;
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.s.quit && self.s.unsaved() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.s.requestQuit()
        }
        self.shortcuts(ui);
        let r = ctx.content_rect();
        let (w, h) = (r.width(), r.height());
        let side = (w * 0.195).clamp(184., 254.);
        let p = ui.painter().clone();
        fill(&p, r, 0, WHITE);
        self.side(ui, side, h);
        if self.s.db.is_some() {
            self.content(ui, side, w, h)
        } else {
            self.empty(ui, boxAt(side, 0., w - side, h - 32.))
        }
        let s = &mut self.s;
        fill(&p, boxAt(side, h - 32., w - side, 32.), 0, SURFACE);
        if s.job.is_none() && s.objects.is_empty() {
            self.find.clear();
        }
        line(&p, side, h - 32., w, h - 32., LINE);
        let selection;
        let msg = if !s.error.is_empty() {
            &s.error
        } else if s.anchor.is_some() {
            selection = format!(
                "已选 {}    ·    Ctrl+C 复制    Esc 取消",
                s.selectionLabel()
            );
            &selection
        } else if !s.message.is_empty() {
            &s.message
        } else if let Some(note) = s.queueNotice() {
            note
        } else if s.pending() > 0 {
            "修改仅保存在内存中"
        } else {
            "右键或长按单元格、行号或列头可打开菜单"
        };
        let status = boxAt(side + 23., h - 32., w - side - 218., 32.);
        clip(
            &p,
            status,
            msg,
            13.,
            if s.error.is_empty() { ACCENT } else { RED },
        );
        hit(ui, status, "status").on_hover_text(msg);
        text(
            &p,
            w - 175.,
            h - 16.,
            &format!("SQLite {}   ·   本地", rusqlite::version()),
            13.,
            MUTED,
        );
        dialog(&ctx, s);
        if s.job.is_some() {
            ctx.request_repaint()
        }
        if s.quit {
            ctx.send_viewport_cmd(ViewportCommand::Close)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn frame(ctx: &Context, app: &mut Workspace, events: Vec<Event>) {
        let modifiers = match events.first() {
            Some(Event::Key { modifiers, .. }) => *modifiers,
            _ => Modifiers::NONE,
        };
        let mut events = events;
        events.insert(0, Event::ModifiersChanged(modifiers));
        let input = RawInput {
            screen_rect: Some(boxAt(0., 0., 1160., 740.)),
            events,
            ..Default::default()
        };
        ctx.run_ui(input, |ui| app.render(ui))
            .textures_delta
            .clear();
        while app.s.poll() {
            std::thread::sleep(std::time::Duration::from_millis(1))
        }
    }
    fn key(ctx: &Context, app: &mut Workspace, key: Key, modifiers: Modifiers) {
        for pressed in [true, false] {
            frame(
                ctx,
                app,
                vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed,
                    repeat: false,
                    modifiers,
                }],
            )
        }
        frame(ctx, app, vec![]);
    }
    fn click(ctx: &Context, app: &mut Workspace, pos: Pos2) {
        pointerClick(ctx, app, pos, PointerButton::Primary);
    }
    fn pointerClick(ctx: &Context, app: &mut Workspace, pos: Pos2, button: PointerButton) {
        frame(ctx, app, vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            frame(
                ctx,
                app,
                vec![Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers: Modifiers::NONE,
                }],
            )
        }
        frame(ctx, app, vec![]);
    }
    #[test]
    fn guiGridMenus() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("menus.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch(
                "CREATE TABLE items(id INTEGER PRIMARY KEY,name TEXT);
             INSERT INTO items VALUES(1,'abc'),(2,'xyz')",
            )
            .unwrap();
        let mut app = Workspace {
            s: Session::new(Some(path)),
            find: String::new(),
            reveal: false,
        };
        let ctx = Context::default();
        fonts(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        let right = |app: &mut Workspace, pos| {
            pointerClick(&ctx, app, pos, PointerButton::Secondary);
            assert!(Popup::is_any_open(&ctx));
        };
        right(&mut app, pos2(800., 320.));
        assert_eq!(app.s.bounds(), (1, 1, 1, 1));
        click(&ctx, &mut app, pos2(832., 340.));
        assert_eq!(app.s.form.as_ref().unwrap().action, Inspect);
        app.s.cancel();
        frame(&ctx, &mut app, vec![]);
        right(&mut app, pos2(275., 320.));
        assert_eq!(app.s.bounds(), (1, 0, 1, 1));
        right(&mut app, pos2(800., 245.));
        assert!(app.s.view.sort.is_empty());
        assert_eq!(app.s.bounds(), (0, 1, 1, 1));
        key(&ctx, &mut app, Key::Escape, Modifiers::NONE);
        right(&mut app, pos2(800., 320.));
        assert_eq!(app.s.bounds(), (0, 1, 1, 1));
        click(&ctx, &mut app, pos2(832., 340.));
        assert_eq!(app.s.clipboard, "abc\nxyz");

        app.s.db.as_mut().unwrap().mode = Mode::Safe;
        right(&mut app, pos2(275., 320.));
        click(&ctx, &mut app, pos2(310., 442.));
        assert_eq!(app.s.form.as_ref().unwrap().action, Delete);
        assert_eq!(app.s.pending(), 0);
        app.s.cancel();
        frame(&ctx, &mut app, vec![]);

        let pos = pos2(800., 245.);
        let touch = |phase| Event::Touch {
            device_id: TouchDeviceId(0),
            id: TouchId(1),
            phase,
            pos,
            force: None,
        };
        let press = |pressed| Event::PointerButton {
            pos,
            button: PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut app,
            vec![
                Event::PointerMoved(pos),
                touch(TouchPhase::Start),
                press(true),
            ],
        );
        for _ in 0..60 {
            frame(&ctx, &mut app, vec![]);
        }
        frame(
            &ctx,
            &mut app,
            vec![touch(TouchPhase::End), press(false), Event::PointerGone],
        );
        assert!(Popup::is_any_open(&ctx));
        assert_eq!(app.s.bounds(), (0, 1, 1, 1));
        assert!(app.s.view.sort.is_empty());
        click(&ctx, &mut app, pos2(832., 370.));
        assert_eq!(app.s.view.sort, vec![("name".into(), true)]);
    }
    #[test]
    fn guiDropColumnConfirmation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("messages.db");
        rusqlite::Connection::open(&path).unwrap().execute_batch(
            "CREATE TABLE messages(id INTEGER PRIMARY KEY,userName TEXT,clientId TEXT,UNIQUE(userName,clientId));
             INSERT INTO messages VALUES(1,'a','b')").unwrap();
        let mut app = Workspace {
            s: Session::new(Some(path)),
            find: String::new(),
            reveal: false,
        };
        let ctx = Context::default();
        fonts(&ctx);
        app.s.db.as_mut().unwrap().switch(Mode::Full).unwrap();
        app.s.col = 1;
        app.s.ask(DropColumn);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        key(&ctx, &mut app, Key::Enter, Modifiers::COMMAND);
        assert_eq!(app.s.form.as_ref().unwrap().action, DropDependencies);
        assert_eq!(app.s.pending(), 0);
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert!(app.s.form.is_none(), "{}", app.s.error);
        assert_eq!(app.s.pending(), 1);
        assert_eq!(app.s.grid.columns[1].name, "clientId");
    }
    #[test]
    fn pinnedQuery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE t(id INTEGER); INSERT INTO t VALUES(1),(2)")
            .unwrap();
        let mut app = Workspace {
            s: Session::new(Some(path)),
            find: String::new(),
            reveal: false,
        };
        let ctx = Context::default();
        fonts(&ctx);
        app.s.ask(Query);
        app.s.submit();
        frame(&ctx, &mut app, vec![]);
        assert_eq!(app.s.queryDraft.as_deref(), Some(app.s.view.query.as_str()));
        app.s.queryDraft = Some("SELECT 42".into());
        click(&ctx, &mut app, pos2(1070., 185.));
        assert_eq!(app.s.view.query, "SELECT 42");
        assert_eq!(app.s.grid.rows.len(), 1);
        frame(&ctx, &mut app, vec![]);
        click(&ctx, &mut app, pos2(300., 191.));
        app.s.queryDraft = Some("SELECT 43".into());
        key(&ctx, &mut app, Key::Enter, Modifiers::COMMAND);
        assert_eq!(app.s.view.query, "SELECT 43");
        app.s.queryDraft = Some("SELECT FROM".into());
        click(&ctx, &mut app, pos2(1070., 185.));
        assert!(!app.s.error.is_empty());
        assert!(app.s.form.is_none());
        assert_eq!(app.s.view.query, "SELECT 43");
        assert_eq!(app.s.queryDraft.as_deref(), Some("SELECT FROM"));
    }
    #[test]
    fn guiSqlAndFilter() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE t(id INTEGER); INSERT INTO t VALUES(1),(2)")
            .unwrap();
        let mut app = Workspace {
            s: Session::new(Some(path)),
            find: String::new(),
            reveal: false,
        };
        let ctx = Context::default();
        fonts(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![]);
        }
        key(&ctx, &mut app, Key::F3, Modifiers::NONE);
        app.s.form.as_mut().unwrap().fields[1].1 = "id=2".into();
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(app.s.grid.rows.len(), 1);
        key(&ctx, &mut app, Key::F6, Modifiers::NONE);
        key(&ctx, &mut app, Key::F4, Modifiers::NONE);
        assert!(app.s.form.as_ref().unwrap().fields[0].1.contains("\nFROM"));
        key(&ctx, &mut app, Key::Escape, Modifiers::NONE);
        key(&ctx, &mut app, Key::A, Modifiers::COMMAND);
        assert_eq!(app.s.form.as_ref().unwrap().action, CsvTable);
    }
    #[test]
    fn guiPasteRange() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grid.db");
        rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO items VALUES(1,'abc'),(2,'xyz')").unwrap();
        let mut app = Workspace {
            s: Session::new(Some(path)),
            find: String::new(),
            reveal: false,
        };
        app.s.db.as_mut().unwrap().switch(Mode::Safe).unwrap();
        let ctx = Context::default();
        fonts(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![])
        }
        key(&ctx, &mut app, Key::ArrowRight, Modifiers::NONE);
        key(&ctx, &mut app, Key::ArrowDown, Modifiers::SHIFT);
        frame(&ctx, &mut app, vec![Event::Copy]);
        assert_eq!(app.s.clipboard, "abc\nxyz");
        frame(&ctx, &mut app, vec![Event::Paste("一\n二".into())]);
        assert_eq!(app.s.form.as_ref().unwrap().action, Paste);
        frame(&ctx, &mut app, vec![]);
        key(&ctx, &mut app, Key::Enter, Modifiers::COMMAND);
        assert_eq!(app.s.pending(), 1, "{}", app.s.error);
        assert_eq!(crate::database::display(&app.s.grid.rows[1][1]), "二");
    }
    #[test]
    fn guiCreate() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.db");
        let mut app = Workspace {
            s: Session::new(None),
            find: String::new(),
            reveal: false,
        };
        let ctx = Context::default();
        fonts(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![])
        }
        click(&ctx, &mut app, pos2(778., 456.));
        assert_eq!(app.s.form.as_ref().unwrap().action, Create);
        frame(
            &ctx,
            &mut app,
            vec![Event::Text(path.display().to_string())],
        );
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(app.s.form.as_ref().unwrap().action, CreateConfirm);
        assert!(!path.exists());
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert!(path.exists() && app.s.db.is_some(), "{}", app.s.error);
        assert_eq!(app.s.mode(), Mode::Read);
    }
    #[test]
    fn guiEditAndSave() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("grid.db");
        rusqlite::Connection::open(&path).unwrap().execute_batch("CREATE TABLE items(id INTEGER PRIMARY KEY,name TEXT); INSERT INTO items VALUES(1,'abc')").unwrap();
        let mut app = Workspace {
            s: Session::new(Some(path.clone())),
            find: String::new(),
            reveal: false,
        };
        let ctx = Context::default();
        fonts(&ctx);
        for _ in 0..3 {
            frame(&ctx, &mut app, vec![])
        }
        click(&ctx, &mut app, pos2(940., 32.));
        assert_eq!(app.s.form.as_ref().unwrap().action, Switch);
        key(&ctx, &mut app, Key::Num2, Modifiers::NONE);
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(app.s.mode(), Mode::Safe);
        click(&ctx, &mut app, pos2(900., 284.));
        assert_eq!(app.s.col, 1);
        key(&ctx, &mut app, Key::F4, Modifiers::NONE);
        assert_eq!(app.s.form.as_ref().unwrap().action, Edit);
        frame(&ctx, &mut app, vec![Event::Text("x".into())]);
        key(&ctx, &mut app, Key::Enter, Modifiers::COMMAND);
        assert_eq!(app.s.pending(), 1, "{}", app.s.error);
        key(&ctx, &mut app, Key::S, Modifiers::COMMAND);
        assert_eq!(app.s.form.as_ref().unwrap().action, Review);
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(app.s.form.as_ref().unwrap().action, Confirm);
        let read = || {
            rusqlite::Connection::open(&path)
                .unwrap()
                .query_row("SELECT name FROM items", [], |r| r.get::<_, String>(0))
                .unwrap()
        };
        assert_eq!(read(), "abc");
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert_eq!(read(), "abcx", "{}", app.s.error);
        assert!(dir.path().join("grid.db.bak1").is_file());
        key(&ctx, &mut app, Key::R, Modifiers::COMMAND);
        assert_eq!(app.s.form.as_ref().unwrap().action, BackupList);
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert!(app.s.backupOnly(), "{}", app.s.error);
        key(&ctx, &mut app, Key::F2, Modifiers::NONE);
        assert!(app.s.form.is_none());
        click(&ctx, &mut app, pos2(1080., 31.));
        assert!(!app.s.backupOnly());
        assert_eq!(read(), "abcx");
        let sidebar = pos2(68., 625.);
        click(&ctx, &mut app, sidebar);
        key(&ctx, &mut app, Key::Enter, Modifiers::NONE);
        assert!(app.s.hasOriginal());
        click(&ctx, &mut app, sidebar);
        assert!(!app.s.backupOnly());
        assert_eq!(app.s.mode(), Mode::Safe);
    }
}
