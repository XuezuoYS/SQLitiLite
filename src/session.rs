use crate::{backup, database::*, settings};
mod queryFocus;
use anyhow::{Context, Result, bail, ensure};
use rusqlite::types::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Open,
    Create,
    CreateConfirm,
    Switch,
    Filter,
    Query,
    Recent,
    Write,
    Script,
    Plan,
    Fill,
    Paste,
    Blob,
    BlobImport,
    BlobExport,
    ExportConfirm,
    CsvImport,
    CsvPreview,
    CsvExport,
    CsvTable,
    Edit,
    Inspect,
    Structure,
    RenameTable,
    RenameColumn,
    DropTable,
    DropColumn,
    DropDependencies,
    DropIndex,
    BackupList,
    Insert,
    Duplicate,
    Delete,
    Table,
    Column,
    Index,
    Review,
    Confirm,
    Discard,
    Quit,
    Help,
    Settings,
}
use Action::*;
#[derive(Clone)]
pub struct Form {
    pub scope: Option<crate::csv::Scope>,
    pub bytes: Option<std::sync::Arc<Vec<u8>>>,
    target: Option<PathBuf>,
    dropName: Option<String>,
    pub choices: Vec<String>,
    sources: Vec<(PathBuf, String)>,

    pub action: Action,
    pub title: String,
    pub note: String,
    pub fields: Vec<(String, String)>,
    pub focus: usize,
    pub initial: bool,
    pub offset: usize,
    pub blobLines: usize,
    pub blobLine: usize,
}
impl Form {
    fn new(action: Action, title: &str, note: &str) -> Self {
        Self {
            scope: None,
            bytes: None,
            target: None,
            dropName: None,
            choices: Vec::new(),
            sources: Vec::new(),

            action,
            title: title.into(),
            note: note.into(),
            fields: vec![],
            focus: 0,
            initial: true,
            offset: 0,
            blobLines: PAGE_SIZES[0],
            blobLine: 0,
        }
    }
    fn field(&mut self, name: &str, value: &str) {
        self.fields.push((name.into(), value.into()))
    }
    fn value(&self, i: usize) -> &str {
        &self.fields[i].1
    }
    pub fn sql(&self) -> bool {
        matches!(self.action, Query | Write | Script | Plan)
    }
    pub fn blobPage(&mut self, next: bool, stride: usize) {
        if let Some(bytes) = &self.bytes {
            self.offset = if next {
                (self.offset + 1).min(
                    bytes
                        .len()
                        .div_ceil(stride * self.blobLines)
                        .saturating_sub(1),
                )
            } else {
                self.offset.saturating_sub(1)
            };
            self.blobLine = 0;
            self.note = crate::editing::dump(bytes, self.offset, stride, self.blobLines);
        }
    }
    pub fn resizeBlob(&mut self, lines: usize, stride: usize) {
        if let Some(bytes) = &self.bytes {
            self.offset = self.offset * self.blobLines / lines;
            self.blobLines = lines;
            self.blobLine = 0;
            self.note = crate::editing::dump(bytes, self.offset, stride, lines);
        }
    }
    pub fn designerColumn(&mut self, add: bool) {
        if self.action != Table {
            return;
        }
        if add && self.fields.len() < 259 {
            self.focus = self.fields.len();
            self.field("列名", "");
            self.field("类型", "TEXT");
        } else if !add && self.fields.len() > 3 {
            let idx = if self.focus >= 3 {
                3 + (self.focus - 3) / 2 * 2
            } else {
                self.fields.len() - 2
            };
            self.fields.drain(idx..idx + 2);
            self.focus = self.focus.min(self.fields.len() - 1);
        }
    }
    pub fn closeOnly(&self) -> bool {
        matches!(self.action, Help | Inspect)
            || (self.action == Structure
                && self
                    .fields
                    .first()
                    .is_none_or(|(_, value)| value.trim().is_empty()))
    }
    pub fn accept(&self) -> &'static str {
        match self.action {
            _ if self.closeOnly() => "关闭",
            Review | Create => "下一步",
            CreateConfirm => "确认创建",
            Settings => "保存设置",
            Structure => "下一步",
            BackupList => "只读打开",
            RenameTable | RenameColumn | DropColumn | DropTable | DropIndex => "暂存修改",
            DropDependencies => "确认并暂存",
            Confirm => "确认写入",
            Edit | Insert | Delete | Table | Column | Index | Write => "暂存修改",
            Quit => "放弃并退出",
            Discard => "放弃修改",
            Query => "运行查询",
            Plan => "查看计划",
            Script | Paste | Fill | BlobImport | CsvPreview => "暂存修改",
            Blob | BlobExport | CsvImport | CsvExport | CsvTable => "下一步",
            ExportConfirm => "确认导出",
            Recent => "载入查询",
            Open => "打开文件",
            _ => "确定",
        }
    }
}
#[derive(Default)]
pub struct Session {
    original: Option<Box<Session>>,
    pub anchor: Option<(usize, usize)>,
    pub clipboard: String,
    pub job: Option<crate::worker::Job>,
    pub db: Option<Database>,
    pub objects: Vec<Object>,
    pub view: View,
    pub grid: Grid,
    pub queryDraft: Option<String>,
    queryStart: Option<queryFocus::SavedCell>,
    pub row: usize,
    pub col: usize,
    pub form: Option<Form>,
    pub message: String,
    pub error: String,
    pub backups: usize,
    pub quit: bool,
    config: Option<PathBuf>,
    pub recent: Vec<String>,
    draft: Option<Form>,
    pub revision: u64,
}
pub(crate) fn parse(s: &str) -> Result<Value> {
    if s == "NULL" {
        return Ok(Value::Null);
    }
    if let Some(t) = s.strip_prefix("text:") {
        return Ok(Value::Text(t.into()));
    }
    if let Some(t) = s.strip_prefix("hex:") {
        ensure!(t.len() % 2 == 0 && t.is_ascii(), "请填写完整的十六进制字节");
        return Ok(Value::Blob(
            (0..t.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&t[i..i + 2], 16))
                .collect::<Result<_, _>>()?,
        ));
    }
    if let Ok(i) = s.parse() {
        return Ok(Value::Integer(i));
    }
    if let Ok(x) = s.parse::<f64>()
        && x.is_finite()
    {
        return Ok(Value::Real(x));
    }
    Ok(Value::Text(s.into()))
}
pub(crate) fn editText(v: &Value) -> String {
    match v {
        Value::Text(s) if s.is_empty() || parse(s).ok().as_ref() != Some(v) => format!("text:{s}"),
        Value::Real(x) => format!("{x:?}"),
        Value::Blob(b) => format!(
            "hex:{}",
            b.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ),
        _ => display(v),
    }
}
fn validName(s: &str) -> Result<String> {
    ensure!(
        !s.trim().is_empty() && !s.contains('\0') && !s.to_ascii_lowercase().starts_with("sqlite_"),
        "名称不能为空或使用 SQLite 保留名称"
    );
    Ok(quote(s))
}
fn columnDefinition(name: &str, ty: &str) -> Result<String> {
    let ty = ty.trim().to_ascii_uppercase();
    ensure!(
        ["INTEGER", "REAL", "TEXT", "BLOB", "NUMERIC"].contains(&ty.as_str()),
        "列类型须为 INTEGER、REAL、TEXT、BLOB 或 NUMERIC"
    );
    Ok(format!("{} {ty}", validName(name)?))
}
impl Session {
    #[cfg(test)]
    pub fn new(path: Option<PathBuf>) -> Self {
        Self::withConfig(path, None)
    }
    pub fn withConfig(path: Option<PathBuf>, config: Option<PathBuf>) -> Self {
        let mut app = Self {
            config,
            backups: settings::DEFAULT,
            ..Default::default()
        };
        if let Some(path) = path {
            app.run(|s| s.open(&path))
        } else {
            app.run(Self::reloadSettings)
        }
        app
    }
    fn reloadSettings(&mut self) -> Result<()> {
        if let Some(path) = &self.config {
            self.backups = settings::load(path)
                .with_context(|| format!("请检查全局设置 {}", path.display()))?;
        }
        Ok(())
    }
    pub fn run(&mut self, f: impl FnOnce(&mut Self) -> Result<()>) {
        self.error.clear();
        self.message.clear();
        if let Err(e) = f(self) {
            self.error = format!("{e:#}")
        }
    }
    pub fn mode(&self) -> Mode {
        self.db.as_ref().map_or(Mode::Read, |d| d.mode)
    }
    pub fn backupOnly(&self) -> bool {
        self.db.as_ref().is_some_and(|d| d.backupOnly)
    }
    pub fn hasOriginal(&self) -> bool {
        self.original.is_some()
    }
    pub fn unsaved(&self) -> bool {
        self.pending() > 0 || self.original.as_ref().is_some_and(|s| s.pending() > 0)
    }
    pub fn pending(&self) -> usize {
        self.db.as_ref().map_or(0, |d| d.changes.len())
    }
    pub fn queueNotice(&self) -> Option<&'static str> {
        self.db.as_ref().filter(|d| d.queued).map(|d| {
            if d.changes.is_empty() {
                "大库队列 · 保存前不执行修改"
            } else if self.view.query.is_empty() && !self.view.schema {
                "大库队列 · ~ 已改  - 待删 · 新增和结构见核对清单"
            } else {
                "大库队列 · 当前显示原库，未执行修改"
            }
        })
    }
    pub fn rowMark(&self, i: usize) -> &'static str {
        self.grid
            .marks
            .iter()
            .find(|e| e.0 == i)
            .map_or("", |e| e.1)
    }
    pub fn name(&self) -> String {
        self.db
            .as_ref()
            .and_then(|d| d.path.file_name())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "未打开数据库".into())
    }
    pub fn open(&mut self, path: &Path) -> Result<()> {
        ensure!(!self.unsaved(), "请先返回原库保存或放弃修改");
        let db = Database::open(path)?;
        if let Err(e) = self.reloadSettings() {
            self.message = format!("{e:#}");
        }
        self.original = None;
        self.db = Some(db);
        self.view = View::default();
        self.queryStart = None;
        self.queryDraft = None;
        self.form = None;
        self.recent.clear();
        self.clipboard.clear();
        self.draft = None;
        self.grid = Grid::default();
        self.objects.clear();
        self.refresh()
    }
    pub fn refresh(&mut self) -> Result<()> {
        let db = self.db.as_ref().context("请先打开文件")?;
        self.objects = db.objects()?;
        if !self.objects.iter().any(|t| t.name == self.view.table) {
            self.view = View {
                pageSize: self.view.pageSize,
                table: self
                    .objects
                    .first()
                    .map(|x| x.name.clone())
                    .unwrap_or_default(),
                ..Default::default()
            };
        }
        // A schema edit or undo can invalidate an otherwise valid data view.
        if !self.view.table.is_empty()
            && self.view.query.is_empty()
            && !self.view.schema
            && (!self.view.sort.is_empty() || !self.view.condition.is_empty())
        {
            let columns = db.columns(&self.view.table)?;
            if self.view.validateOrder(&columns).is_err() {
                self.view
                    .sort
                    .retain(|(name, _)| columns.iter().any(|c| c.name == *name));
                self.view.page = 0;
            }
            if self.view.whereClause(&columns).is_err() {
                self.view.condition.clear();
                self.view.page = 0;
            }
        }
        self.grid = Grid::default();
        self.row = 0;
        self.col = 0;
        self.load(self.view.clone())
    }
    fn load(&mut self, v: View) -> Result<()> {
        if !v.query.is_empty() {
            self.rememberQueryStart();
        }
        self.loadPage(v, None, None)?;
        if self.view.query.is_empty() {
            self.queryStart = None;
        }
        self.queryDraft = None;
        Ok(())
    }
    fn loadPage(
        &mut self,
        mut v: View,
        boundary: Option<(i64, bool)>,
        total: Option<usize>,
    ) -> Result<()> {
        let db = self.db.as_mut().context("请先打开文件")?;
        let mut grid = db.read(&v, boundary, total)?;
        if grid.rows.is_empty() && v.page > 0 {
            v.page = 0;
            grid = db.read(&v, None, None)?;
            let last = grid.total.saturating_sub(1) / v.size();
            if last > 0 {
                v.page = last;
                grid = db.read(&v, None, Some(grid.total))?;
            }
        }
        self.view = v;
        self.anchor = None;
        self.grid = grid;
        self.row = 0;
        self.col = 0;
        self.revision += 1;
        Ok(())
    }
    pub fn select(&mut self, index: usize) -> Result<()> {
        let table = self.objects.get(index).context("没有数据表")?.name.clone();
        self.load(View {
            pageSize: self.view.pageSize,
            table,
            ..Default::default()
        })
    }
    pub fn defaultQuery(&self) -> String {
        if self.view.table.is_empty() {
            "SELECT name, type FROM sqlite_schema".into()
        } else {
            format!("SELECT * FROM {}", quote(&self.view.table))
        }
    }
    pub fn tab(&mut self, schema: bool) -> Result<()> {
        self.load(View {
            pageSize: self.view.pageSize,
            table: self.view.table.clone(),
            schema,
            ..Default::default()
        })
    }
    pub fn pageLabel(&self) -> String {
        format!(
            "第 {} / {} 页",
            self.view.page + 1,
            self.grid.total.div_ceil(self.view.size()).max(1)
        )
    }
    pub fn resizePage(&mut self, size: usize) -> Result<()> {
        ensure!(PAGE_SIZES.contains(&size), "无效的每页行数");
        let mut v = self.view.clone();
        v.page = (v.offset() + self.row) / size;
        v.pageSize = Some(size);
        let row = self.view.offset() + self.row - v.offset();
        let col = self.col;
        self.loadPage(v, None, Some(self.grid.total))?;
        self.row = row.min(self.grid.rows.len().saturating_sub(1));
        self.col = col.min(self.grid.columns.len().saturating_sub(1));
        Ok(())
    }
    pub fn page(&mut self, next: bool) -> Result<()> {
        let mut v = self.view.clone();
        if next && self.grid.more {
            v.page += 1
        } else if !next && v.page > 0 {
            v.page -= 1
        } else {
            return Ok(());
        }
        let boundary = if self.grid.rowidOrder {
            let keys = if next {
                self.grid.keys.last()
            } else {
                self.grid.keys.first()
            };
            match keys.and_then(|k| k.first()) {
                Some(Value::Integer(key)) => Some((*key, next)),
                _ => None,
            }
        } else {
            None
        };
        let col = self.col;
        self.loadPage(v, boundary, Some(self.grid.total))?;
        self.col = col.min(self.grid.columns.len().saturating_sub(1));
        Ok(())
    }
    pub fn sort(&mut self, i: usize) -> Result<()> {
        let name = &self.grid.columns.get(i).context("无效列")?.name;
        let desc = matches!(self.view.sort.as_slice(),[(n,false)] if n==name);
        self.sortColumn(i, desc)
    }
    pub fn sortColumn(&mut self, i: usize, desc: bool) -> Result<()> {
        ensure!(
            !self.view.schema && self.view.query.is_empty(),
            "仅数据表支持点击排序"
        );
        let mut v = self.view.clone();
        let name = self.grid.columns.get(i).context("无效列")?.name.clone();
        v.sort = vec![(name, desc)];
        v.page = 0;
        self.load(v)
    }
    pub fn history(&mut self, redo: bool) -> Result<()> {
        self.db.as_mut().context("请先打开文件")?.undo(redo)?;
        self.refresh()
    }
    pub fn requestQuit(&mut self) {
        if self.unsaved() {
            self.ask(Quit)
        } else {
            self.quit = true
        }
    }
    pub fn cellAction(&self) -> Action {
        if self.mode() == Mode::Read || !self.grid.ordinary || self.grid.keyNames.is_empty() {
            Inspect
        } else {
            Edit
        }
    }
    pub fn ask(&mut self, a: Action) {
        self.run(|s| {
            if a == BackupList
                && let Some(mut original) = s.original.take()
            {
                original.backups = s.backups;
                *s = *original;
                return Ok(());
            }
            if matches!(a, Settings | Review) {
                s.reloadSettings()?;
            }
            let next = s.makeForm(a)?;
            if a == Recent {
                s.draft = s.form.take().filter(|f| f.action == Query);
            }
            s.form = Some(next);
            Ok(())
        })
    }
    fn makeForm(&self, a: Action) -> Result<Form> {
        let simple = |t: &str, n: &str| Form::new(a, t, n);
        let field = |t: &str, n: &str, k: &str, v: &str| {
            let mut f = simple(t, n);
            f.field(k, v);
            f
        };
        match a {
            Create => {
                ensure!(!self.unsaved(), "请先返回原库保存或放弃修改");
                return Ok(field(
                    "1 / 2    新建数据库",
                    "输入新文件的路径，例如 notes.db。不会覆盖已有文件。",
                    "文件路径",
                    "",
                ));
            }
            Open => {
                ensure!(!self.unsaved(), "请先返回原库保存或放弃修改");
                return Ok(field(
                    "打开数据库",
                    "只读打开现有 SQLite 文件",
                    "文件路径",
                    "",
                ));
            }
            Help => {
                return Ok(simple(
                    "快捷键",
                    "终端可用 1–9、0 代替 F1–F10，h/j/k/l 移动，n/p 翻页，z 切换每页行数。\ns 核对保存，q 退出。SQL 中 Ctrl+N 换行，Ctrl+T 格式化，Ctrl+G 补全。\n终端按 Shift+Tab 切换 SQL 和表格，F6 或 Esc 关闭查询。\nCtrl+O  打开文件     Ctrl+K  新建库\nF2  编辑模式     F3  筛选     Ctrl+L  最近查询\nF4  查看或编辑     F5  管理结构     F6  查询 SQL     F7  暂存 SQL\nCtrl+T  写入脚本     Ctrl+P  执行计划     Ctrl+G  BLOB\nCtrl+W  导入 CSV     Ctrl+X  导出本页 CSV    Ctrl+A  导出全表\nShift+方向键  选区    Ctrl+C / V  复制 / 粘贴    Ctrl+F  填充\nF8  新建表     F9  追加列     F10  索引\nAlt+S  结构 / 数据     Ctrl+N  新增行     Ctrl+E  复制行     Del  删除行\nCtrl+Z / Y  撤销 / 重做     Ctrl+S  核对保存\nCtrl+B  备份设置     Ctrl+R  查看备份 / 返回原库\nCtrl+D  放弃修改     Ctrl+Q  退出\n终端用 Tab 切换区域或字段，空格排序，PgUp / PgDn 翻页。",
                ));
            }
            Settings => {
                return Ok(field(
                    "全局备份设置",
                    "所有数据库共用，图形和终端界面均生效。减少代数后，各库在下次备份时移除多余的旧备份。",
                    "保留代数 · 1 到 9",
                    &self.backups.to_string(),
                ));
            }
            Quit => {
                return Ok(simple(
                    "放弃修改并退出？",
                    "尚未保存的修改将丢失。取消可返回核对。",
                ));
            }
            _ => {}
        }
        let db = self.db.as_ref().context("请先打开数据库")?;
        ensure!(
            !db.backupOnly || !matches!(a, Switch | Review | BackupList),
            "备份文件仅可只读浏览"
        );
        if matches!(
            a,
            RenameTable | RenameColumn | DropColumn | DropTable | DropIndex
        ) {
            ensure!(
                db.mode == Mode::Full && !self.view.table.is_empty(),
                "结构变更需要完全放行模式并选择普通表"
            );
            ensure!(
                self.objects
                    .iter()
                    .any(|o| o.name == self.view.table && o.kind == "table"),
                "仅支持普通表"
            );
        }
        if matches!(
            a,
            Edit | Delete
                | Insert
                | Duplicate
                | Write
                | Script
                | Column
                | Table
                | Index
                | Fill
                | Paste
                | BlobImport
                | CsvImport
                | CsvPreview
        ) {
            ensure!(db.mode != Mode::Read, "只读模式，按 F2 切换编辑模式")
        }
        if matches!(
            a,
            Edit | Delete
                | Insert
                | Duplicate
                | Column
                | Index
                | Fill
                | Paste
                | BlobImport
                | CsvImport
                | CsvPreview
        ) {
            ensure!(
                self.grid.ordinary && !self.view.schema && self.view.query.is_empty(),
                "请先选中普通表的数据页"
            );
        }
        let typed = "NULL 表示空值。数字自动识别，text: 强制文本，hex: 输入二进制。";
        Ok(match a {
            Fill => field(
                "填充所选区域",
                &format!(
                    "{}。整组暂存，主键与生成列不可批量修改。\n{typed}",
                    self.selectionLabel()
                ),
                "统一填入",
                "",
            ),
            Paste => field(
                "粘贴到表格",
                &format!("从选区左上角开始，按制表符分列、换行分行。\n{typed}"),
                "粘贴内容",
                &self.clipboard,
            ),
            Blob => {
                let value = self
                    .grid
                    .rows
                    .get(self.row)
                    .and_then(|r| r.get(self.col))
                    .context("请选择单元格")?;
                let binary = matches!(value, Value::Blob(_)) || crate::editing::largeBlob(value);
                if !binary {
                    return self.makeForm(BlobImport);
                }
                let bytes = std::sync::Arc::new(self.blobBytes()?);
                let mut f = field(
                    "BLOB · 十六进制",
                    &crate::editing::dump(&bytes, 0, 16, PAGE_SIZES[0]),
                    "操作编号",
                    "1",
                );
                f.bytes = Some(bytes);
                f.choices.push("导出到新文件".into());
                if self.mode() != Mode::Read && self.grid.ordinary {
                    f.choices.push("从文件替换".into());
                }
                f
            }
            CsvImport => field(
                "导入 CSV",
                "按表头向当前表追加新行，先预览再暂存。UTF-8，最多 8 MiB 和 4096 格（含表头）。\n使用 NULL、text:、hex: 输入特殊值，留空为空字符串。",
                "源文件",
                "",
            ),
            CsvTable => {
                ensure!(
                    self.grid.ordinary && self.view.query.is_empty() && !self.view.schema,
                    "请先选中普通表的数据页"
                );
                let mut f = field(
                    "流式导出 CSV",
                    "Tab 切换，输入 1 或 2。导出完整字段，BLOB 转十六进制。\n电子表格打开不可信数据时请禁用公式。",
                    "目标文件",
                    "",
                );
                f.field("范围 · 1 全表 / 2 当前筛选和排序", "1");
                f.field("来源 · 1 磁盘 / 2 含暂存预览", "1");
                f
            }
            CsvExport => field(
                "导出本页 CSV",
                "导出当前页的显示值和列名，包含暂存预览。仅创建新文件。\n用电子表格打开不可信数据时请禁用公式。",
                "目标文件",
                "",
            ),
            BlobImport => field(
                "导入 BLOB",
                "文件内容暂存到当前单元格，最大 8 MiB。保存数据库前不会写入。",
                "来源文件",
                "",
            ),
            BlobExport => field(
                "导出 BLOB",
                "另存为新文件，不覆盖已有文件。",
                "目标路径",
                "",
            ),
            Script => {
                ensure!(db.mode == Mode::Full, "仅完全放行模式支持写入脚本");
                field(
                    "写入脚本",
                    "多条写入共用一个事务，一起撤销。禁止手动提交、跨库和返回结果。",
                    "SQL",
                    "",
                )
            }
            Plan => {
                let mut f = self.makeForm(Query)?;
                f.action = Plan;
                f.title = "查询执行计划".into();
                f.note = "输入只读查询，查看 SQLite 的索引与扫描计划。".into();
                f
            }
            BackupList => {
                let slots = backup::browse(&db.path)?;
                ensure!(!slots.is_empty(), "当前数据库还没有备份");
                let mut f = field(
                    "查看备份",
                    "只读打开，Ctrl+R 返回原库。需要还原时请自行处理文件。",
                    "备份序号",
                    "1",
                );
                f.choices = slots
                    .iter()
                    .map(|(path, hash)| {
                        let size = path
                            .metadata()
                            .map(|m| format!("{} KiB", m.len().div_ceil(1024)))
                            .unwrap_or_else(|_| "文件缺失".into());
                        format!(
                            "{}    ·    {size}    ·    {}",
                            path.file_name().unwrap_or_default().to_string_lossy(),
                            if hash.is_empty() {
                                "无清单"
                            } else {
                                "打开时校验"
                            }
                        )
                    })
                    .collect();
                f.sources = slots;
                f
            }
            Structure => {
                let ddl = db.schema(&self.view.table)?;
                if db.mode == Mode::Full
                    && self
                        .objects
                        .iter()
                        .any(|o| o.name == self.view.table && o.kind == "table")
                {
                    let mut f = field("管理表结构", &ddl, "操作编号 · 留空只查看", "");
                    f.choices = ["重命名表", "重命名列", "删除列", "删除表", "删除索引"]
                        .map(str::to_owned)
                        .into();
                    f
                } else {
                    simple("结构定义", &ddl)
                }
            }
            RenameTable => field(
                "重命名表",
                "可能影响引用旧表名的程序。",
                "新表名",
                &self.view.table,
            ),
            RenameColumn | DropColumn => {
                let mut form = field(
                    if a == RenameColumn {
                        "重命名列"
                    } else {
                        "删除列"
                    },
                    if a == RenameColumn {
                        "改名会影响依赖原列名的程序。"
                    } else {
                        "删除列会丢失该列的所有数据。如需移除关联约束或索引，会先请你核对。"
                    },
                    "原列名",
                    if self.grid.ordinary {
                        self.grid
                            .columns
                            .get(self.col)
                            .map_or("", |c| c.name.as_str())
                    } else if self.view.schema {
                        match self.grid.rows.get(self.row).and_then(|r| r.first()) {
                            Some(Value::Text(name)) => name,
                            _ => "",
                        }
                    } else {
                        ""
                    },
                );
                if a == RenameColumn {
                    form.field("新列名", "")
                }
                form
            }
            DropTable => field(
                "删除整张表",
                &format!("将删除 {} 和表中全部数据。", self.view.table),
                "输入完整表名确认",
                "",
            ),
            DropIndex => field(
                "删除索引",
                "仅允许删除所选表的显式索引。删除唯一索引可能放宽约束。",
                "索引名",
                "",
            ),
            Switch => {
                ensure!(!self.unsaved(), "请先返回原库保存或放弃修改");
                field(
                    "编辑模式",
                    "1  只读    2  安全编辑    3  完全放行\n完全放行允许破坏性 SQL。所有修改仍需两次确认。",
                    "选择模式",
                    &(db.mode as u8 + 1).to_string(),
                )
            }
            Filter => {
                ensure!(
                    !self.view.table.is_empty() && self.view.query.is_empty() && !self.view.schema,
                    "请先切换到表的数据页"
                );
                let mut f = field(
                    "筛选与排序",
                    "快速搜索和条件同时生效。Tab 切换，清空后取消。\n例：(id >= 10 OR name LIKE '李%') AND age IS NOT NULL",
                    "快速搜索",
                    &self.view.filter,
                );
                f.field("条件 · 不写 WHERE", &self.view.condition);
                f.field("排序 · 例 name ASC, id DESC", &self.view.ordering());
                f
            }
            Recent => {
                ensure!(!self.recent.is_empty(), "本次打开后还没有成功的查询");
                let mut f = field(
                    "最近查询",
                    "仅载入编辑器，确认运行后才执行。",
                    "查询序号",
                    "1",
                );
                f.choices = self
                    .recent
                    .iter()
                    .map(|sql| {
                        let mut preview = sql.split_whitespace().collect::<Vec<_>>().join(" ");
                        if preview.chars().count() > 60 {
                            preview = preview.chars().take(59).collect();
                            preview.push('…');
                        }
                        preview
                    })
                    .collect();
                f
            }
            Query => field(
                "SQL 查询",
                "每次一条只读查询。F3 补全，Ctrl+L 查看最近查询。",
                "SQL",
                &if let Some(sql) = &self.queryDraft {
                    sql.clone()
                } else if let Some(sql) = self.recent.first() {
                    sql.clone()
                } else {
                    self.defaultQuery()
                },
            ),
            Write => {
                ensure!(db.mode == Mode::Full, "仅完全放行模式允许手写修改");
                field(
                    "暂存 SQL",
                    "仅支持单条事务内写入。禁止附加库、扩展和自行提交。\n保存时重新执行，时间、随机值等结果可能不同。",
                    "SQL",
                    "",
                )
            }
            Inspect => {
                let v = &self.grid.rows.get(self.row).context("请先选中一行")?[self.col];
                if crate::editing::largeBlob(v) {
                    return self.makeForm(Blob);
                }
                let ty = match v {
                    Value::Null => "NULL",
                    Value::Blob(_) => "BLOB",
                    Value::Text(_) => "TEXT",
                    Value::Integer(_) => "INTEGER",
                    Value::Real(_) => "REAL",
                };
                let content = match v {
                    Value::Blob(_) => editText(v),
                    Value::Text(t) if t.is_empty() => "（空字符串）".into(),
                    _ => display(v),
                };
                simple(
                    "单元格详情",
                    &format!(
                        "{}    /    {ty}\n\n{content}",
                        self.grid.columns[self.col].name
                    ),
                )
            }
            Edit | Delete => {
                ensure!(!self.grid.keyNames.is_empty(), "无法唯一定位该行");
                let r = self.grid.rows.get(self.row).context("请先选中一行")?;
                let key = self.keyLabel();
                if a == Delete {
                    simple(
                        "删除这一行？",
                        &format!(
                            "{} · {key}\n{}",
                            self.view.table,
                            self.grid
                                .columns
                                .iter()
                                .zip(r)
                                .map(|(c, v)| format!("{}   {}", c.name, display(v)))
                                .collect::<Vec<_>>()
                                .join("\n")
                        ),
                    )
                } else {
                    let c = &self.grid.columns[self.col];
                    ensure!(
                        !c.generated && (!c.pk || db.mode == Mode::Full),
                        "主键受保护或此列由数据库计算"
                    );
                    ensure!(
                        !crate::editing::largeBlob(&r[self.col]),
                        "此字段过大，请按 Ctrl+G 查看或替换"
                    );
                    field(
                        "编辑单元格",
                        &format!("{key}\n{typed}"),
                        &c.name,
                        &editText(&r[self.col]),
                    )
                }
            }
            Duplicate => {
                let row = self.grid.rows.get(self.row).context("请先选中要复制的行")?;
                let mut f = Form::new(
                    Insert,
                    "复制为新行",
                    &format!(
                        "主键已留空，请检查唯一值。留空使用默认值，text: 表示空字符串。\n{typed}"
                    ),
                );
                for (c, v) in self.grid.columns.iter().zip(row) {
                    if c.generated {
                        continue;
                    }
                    if c.pk {
                        f.field(&c.name, "");
                    } else {
                        ensure!(
                            !crate::editing::largeBlob(v),
                            "包含仅预览的大字段，无法复制整行"
                        );
                        let value = editText(v);
                        ensure!(parse(&value)?.eq(v), "字段 {} 无法无损复制", c.name);
                        f.field(&c.name, &value);
                    }
                }
                f
            }
            Insert => {
                let mut f = simple(
                    "新增行",
                    &format!("留空使用默认值，text: 表示空字符串。\n{typed}"),
                );
                for c in &self.grid.columns {
                    if !c.generated {
                        f.field(&c.name, "")
                    }
                }
                f
            }
            Table => {
                let mut f = field(
                    "新建表",
                    "请确认不会与原程序未来的表名冲突。\n可用下方设计器追加列，或快速输入 title TEXT, price REAL。",
                    "表名",
                    "",
                );
                f.field("整数主键", "id");
                f.field("快速输入可空列（可留空）", "");
                f
            }
            Column => {
                let mut f = field(
                    "追加可空列",
                    "追加列会改变 SELECT * 的结果。旧程序若省略 INSERT 列名，写入可能失败。安全模式会检查视图和触发器。",
                    "列名",
                    "",
                );
                f.field("类型 · TEXT / INTEGER / REAL / BLOB / NUMERIC", "TEXT");
                if db.mode == Mode::Full {
                    f.field("外键目标表 · 引用单列主键（可留空）", "");
                    f.note = "新列允许空值。外键将限制写入和删除，留空不创建外键。".into();
                }
                f
            }
            Index => {
                ensure!(self.col < self.grid.columns.len(), "请选择列");
                let mut f = field(
                    "新建索引",
                    &format!(
                        "首列为 {}，可再选一列创建组合索引。索引会占用空间，写入可能变慢。",
                        self.grid.columns[self.col].name
                    ),
                    "索引名",
                    "",
                );
                f.field("第二列（可留空）", "");
                if db.mode == Mode::Full {
                    f.field("唯一约束 · 0 关闭 / 1 启用", "0");
                    f.note.push_str("唯一约束会阻止重复值。");
                }
                f
            }
            Discard => simple("放弃全部修改？", "清空暂存和撤销记录，原库保持不变。"),
            Review => {
                ensure!(!db.changes.is_empty(), "没有待保存修改");
                simple(
                    "1 / 2    核对修改",
                    &db.changes
                        .iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let impact = c.affected.map_or_else(
                                || "尚未执行，影响行数未知".into(),
                                |n| format!("预览影响 {n} 行"),
                            );
                            format!("{}.  {}\n{impact}", i + 1, c.title)
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                )
            }
            Confirm => simple(
                "2 / 2    确认写入",
                &format!(
                    "{} · {} 项修改 · 备份 {} 代\n{}\n目标文件\n{}\n\n保存前备份\n{}\n\n请确认目标文件和修改范围。{}",
                    self.mode().label(),
                    self.pending(),
                    self.backups,
                    if db
                        .changes
                        .iter()
                        .any(|c| c.kind == Kind::Row && c.sql.starts_with("DELETE"))
                    {
                        "含删除操作，请确认选中的行。"
                    } else {
                        ""
                    },
                    db.path.display(),
                    backup::destination(&db.path, self.backups, 1).display(),
                    if db.mode == Mode::Full {
                        " 完全放行可能删除数据或破坏结构。"
                    } else {
                        ""
                    }
                ),
            ),
            _ => unreachable!(),
        })
    }
    fn keyLabel(&self) -> String {
        self.keyLabelAt(self.row)
    }
    pub(crate) fn keyLabelAt(&self, row: usize) -> String {
        self.grid
            .keyNames
            .iter()
            .zip(&self.grid.keys[row])
            .map(|(k, v)| format!("{k} = {}", display(v)))
            .collect::<Vec<_>>()
            .join(", ")
    }
    pub fn cancel(&mut self) {
        self.form = self.draft.take().map(|mut form| {
            form.initial = true;
            form
        });
        self.error.clear()
    }
    pub fn submit(&mut self) {
        let Some(f) = self.form.take() else { return };
        self.error.clear();
        self.message.clear();
        if let Err(e) = self.accept(&f) {
            self.error = format!("{e:#}");
            if f.sql()
                && let Some((row, col)) = crate::sql::location(&e, f.value(0))
            {
                self.error = format!("第 {row} 行，第 {col} 列 · {}", self.error);
            }
            if f.action != Confirm || self.pending() > 0 {
                self.form = Some(f)
            }
        }
    }
    fn accept(&mut self, f: &Form) -> Result<()> {
        if f.action == Confirm
            && let Some(path) = &self.config
        {
            ensure!(
                settings::load(path)? == self.backups,
                "全局备份代数已变更，请取消并重新核对"
            );
        }
        match f.action {
            Blob => {
                let mut next = match f.value(0) {
                    "1" => self.makeForm(BlobExport)?,
                    "2" if f.choices.len() > 1 => self.makeForm(BlobImport)?,
                    _ => bail!("请选择操作"),
                };
                if next.action == BlobExport {
                    next.bytes = f.bytes.clone();
                }
                self.form = Some(next);
                return Ok(());
            }
            CsvImport => {
                let bytes =
                    crate::editing::readFile(Path::new(f.value(0).trim().trim_matches('"')))?;
                let change = crate::csv::import(&self.view.table, &self.grid, &bytes)?;
                let mut preview = Form::new(CsvPreview, "核对 CSV 数据", &change.title);
                preview.bytes = Some(std::sync::Arc::new(bytes));
                self.form = Some(preview);
                return Ok(());
            }
            CsvTable => {
                let path = backup::newTarget(Path::new(f.value(0).trim().trim_matches('"')))?;
                ensure!(
                    matches!(f.value(1), "1" | "2") && matches!(f.value(2), "1" | "2"),
                    "范围和来源请填 1 或 2"
                );
                let scope = crate::csv::Scope {
                    filtered: f.value(1) == "2",
                    preview: f.value(2) == "2",
                };
                let db = self.db.as_ref().context("请打开数据库")?;
                db.exportDb(scope.preview)?;
                let range = if scope.filtered {
                    format!(
                        "当前筛选和排序的所有页\n{}  {}",
                        self.view.summary(),
                        self.view.ordering()
                    )
                } else {
                    "全表，忽略筛选和排序".into()
                };
                let origin = if scope.preview {
                    "当前预览，包含已执行的暂存修改"
                } else {
                    "磁盘数据，不含暂存修改"
                };
                let mut next = Form::new(
                    ExportConfirm,
                    "确认导出 CSV",
                    &format!(
                        "{} · {}\n{range}\n{origin}\n仅创建新文件：{}",
                        db.path.display(),
                        quote(&self.view.table),
                        path.display()
                    ),
                );
                next.target = Some(path);
                next.scope = Some(scope);
                self.form = Some(next);
                return Ok(());
            }
            BlobExport | CsvExport => {
                let path = backup::newTarget(Path::new(f.value(0).trim().trim_matches('"')))?;
                let bytes = if f.action == CsvExport {
                    std::sync::Arc::new(crate::csv::page(&self.grid)?)
                } else {
                    f.bytes.clone().context("请重新选择 BLOB")?
                };
                let mut next = Form::new(
                    ExportConfirm,
                    "确认导出文件",
                    &format!(
                        "{} B\n{}\n\n仅写入这个新文件，数据库保持不变。",
                        bytes.len(),
                        path.display()
                    ),
                );
                next.target = Some(path);
                next.bytes = Some(bytes);
                self.form = Some(next);
                return Ok(());
            }
            ExportConfirm => {
                if let Some(scope) = f.scope {
                    let n = crate::csv::stream(
                        self.db.as_ref().context("请打开数据库")?,
                        &self.view,
                        scope,
                        f.target.as_deref().context("缺少路径")?,
                    )?;
                    self.message = format!("已导出 {n} 行  {}", self.queueNotice().unwrap_or(""));
                    return Ok(());
                }
                crate::editing::export(
                    f.target.as_deref().context("缺少路径")?,
                    f.bytes.as_ref().context("缺少内容")?,
                )?;
                self.message = "文件已导出".into();
                return Ok(());
            }
            Create => {
                ensure!(!self.unsaved(), "请先返回原库保存或放弃修改");
                let path = backup::newTarget(Path::new(f.value(0).trim().trim_matches('"')))?;
                let mut next = Form::new(
                    CreateConfirm,
                    "2 / 2    确认创建",
                    &format!(
                        "创建空的 SQLite 数据库\n{}\n\n创建后以只读模式打开。按 F2 切换到安全编辑，再按 F8 建表。",
                        path.display()
                    ),
                );
                next.target = Some(path);
                self.form = Some(next);
                return Ok(());
            }
            CreateConfirm => {
                ensure!(!self.unsaved(), "请先返回原库保存或放弃修改");
                let path = f.target.as_ref().context("缺少文件路径")?;
                backup::createEmpty(path)?;
                return self.open(path).context("文件已创建，但无法打开");
            }
            Open => return self.open(Path::new(f.value(0).trim().trim_matches('"'))),
            Help | Inspect => return Ok(()),
            Settings => {
                let n = f.value(0).parse::<usize>()?;
                ensure!((1..=9).contains(&n), "范围为 1 到 9");
                let path = self
                    .config
                    .as_deref()
                    .context("无法定位当前用户的设置目录")?;
                settings::save(path, n)
                    .with_context(|| format!("无法保存全局设置 {}", path.display()))?;
                self.backups = n;
                self.message = format!("已保存全局设置，所有数据库保留 {n} 代备份");
                return Ok(());
            }
            Quit => {
                self.quit = true;
                return Ok(());
            }
            _ => {}
        }
        let db = self.db.as_mut().context("请先打开数据库")?;
        match f.action {
            Structure => {
                if f.fields.is_empty() || f.value(0).trim().is_empty() {
                    return Ok(());
                }
                let a = match f.value(0).trim() {
                    "1" => RenameTable,
                    "2" => RenameColumn,
                    "3" => DropColumn,
                    "4" => DropTable,
                    "5" => DropIndex,
                    _ => bail!("请输入 1 到 5"),
                };
                self.form = Some(self.makeForm(a)?);
            }
            BackupList => {
                let i = f
                    .value(0)
                    .trim()
                    .parse::<usize>()?
                    .checked_sub(1)
                    .context("序号从 1 开始")?;
                let entry = f.sources.get(i).context("请选择备份")?;
                backup::checkSelection(&db.path, entry)?;
                let mut preview = Self {
                    config: self.config.clone(),
                    backups: self.backups,
                    ..Default::default()
                };
                preview.open(&entry.0)?;
                ensure!(preview.backupOnly(), "请选择备份文件");
                preview.message = "备份只读 · Ctrl+R 返回原库".into();
                preview.original = Some(Box::new(std::mem::take(self)));
                *self = preview;
            }
            Switch => db.switch(match f.value(0).trim() {
                "1" => Mode::Read,
                "2" => Mode::Safe,
                "3" => Mode::Full,
                _ => bail!("请选择 1、2 或 3"),
            })?,
            Recent => {
                let index = f
                    .value(0)
                    .trim()
                    .parse::<usize>()?
                    .checked_sub(1)
                    .context("序号从 1 开始")?;
                let mut query = self.makeForm(Query)?;
                query.fields[0].1 = self.recent.get(index).context("无效的查询序号")?.clone();
                self.draft = None;
                self.form = Some(query);
                return Ok(());
            }
            Query | Filter | Plan => {
                let mut v = View {
                    pageSize: self.view.pageSize,
                    table: self.view.table.clone(),
                    ..Default::default()
                };
                if f.action == Filter {
                    v.filter = f.value(0).into();
                    v.condition = f.value(1).trim().into();
                    v.sort = crate::filter::sort(f.value(2), &self.grid.columns)?;
                } else if f.action == Plan {
                    v.query = format!("EXPLAIN QUERY PLAN {}", f.value(0))
                } else {
                    ensure!(!f.value(0).trim().is_empty(), "请输入查询语句");
                    v.query = f.value(0).into();
                }
                self.load(v)?;
                if f.action == Query && self.view.query.len() <= 64 * 1024 {
                    self.recent.retain(|q| q != &self.view.query);
                    self.recent.insert(0, self.view.query.clone());
                    self.recent.truncate(9);
                }
                return Ok(());
            }
            Review => {
                self.form = Some(self.makeForm(Confirm)?);
                return Ok(());
            }
            Confirm => {
                db.commit(self.backups)?;
                self.message = "已保存，备份已验证".into();
                self.view.query.clear();
                self.refresh()
                    .context("修改已提交，界面刷新失败，请重新打开核对")?
            }
            Discard => {
                db.discard();
                self.view.query.clear();
                self.refresh()?
            }
            _ => {
                let op = if matches!(f.action, DropColumn | DropDependencies) {
                    let name = f.dropName.as_deref().unwrap_or_else(|| f.value(0));
                    let (op, confirm) = db.dropColumn(&self.view.table, name)?;
                    if f.action == DropDependencies {
                        ensure!(f.note == op.title, "依赖已变化，请重新核对");
                    } else if confirm {
                        let mut next = Form::new(DropDependencies, "核对删除范围", &op.title);
                        next.dropName = Some(name.to_owned());
                        self.form = Some(next);
                        return Ok(());
                    }
                    op
                } else {
                    self.operation(f)?
                };
                self.db.as_mut().unwrap().stage(op)?;
                self.view.query.clear();
                let (row, col) = (self.row, self.col);
                if let Err(e) = self.refresh() {
                    self.error = format!("已暂存，但刷新失败：{e}");
                    return Ok(());
                }
                if matches!(f.action, Edit | Delete | BlobImport | Fill | Paste) {
                    self.row = row.min(self.grid.rows.len().saturating_sub(1));
                    self.col = col.min(self.grid.columns.len().saturating_sub(1))
                }
                if self.queueNotice().is_none() {
                    self.message = "已暂存到内存".into();
                }
            }
        }
        Ok(())
    }
    fn operation(&self, f: &Form) -> Result<Change> {
        let t = quote(&self.view.table);
        let mut args = vec![];
        let (sql, title, kind) = match f.action {
            CsvPreview => {
                return crate::csv::import(
                    &self.view.table,
                    &self.grid,
                    f.bytes.as_ref().context("缺少 CSV 数据")?,
                );
            }
            Fill | Paste => return self.matrixChange(f.value(0), f.action == Fill),
            BlobImport => {
                let bytes =
                    crate::editing::readFile(Path::new(f.value(0).trim().trim_matches('"')))?;
                return self
                    .cellChange(self.row, self.col, Value::Blob(bytes), false)?
                    .context("内容未改变");
            }
            Script => (
                f.value(0).into(),
                format!("整组写入脚本\n{}", f.value(0)),
                Kind::Script,
            ),
            Edit => {
                return self
                    .cellChange(self.row, self.col, parse(f.value(0))?, false)?
                    .context("值没有变化");
            }
            Delete => {
                let keys = self
                    .grid
                    .keyNames
                    .iter()
                    .map(|k| format!("{} IS ?", quote(k)))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                args.extend(self.grid.keys[self.row].clone());
                (
                    format!("DELETE FROM {t} WHERE {keys}"),
                    format!("删除 {t} · {}", self.keyLabel()),
                    Kind::Row,
                )
            }
            Insert => {
                let mut names = vec![];
                for (k, v) in &f.fields {
                    if !v.is_empty() {
                        names.push(quote(k));
                        args.push(parse(v)?)
                    }
                }
                let suffix = if names.is_empty() {
                    "DEFAULT VALUES".into()
                } else {
                    format!(
                        "({}) VALUES ({})",
                        names.join(","),
                        vec!["?"; args.len()].join(",")
                    )
                };
                (
                    format!("INSERT OR ABORT INTO {t} {suffix}"),
                    format!("新增 {t} {suffix} {args:?}"),
                    Kind::Row,
                )
            }
            _ => {
                let sql = match f.action {
                    RenameTable => format!("ALTER TABLE {t} RENAME TO {}", validName(f.value(0))?),
                    RenameColumn => format!(
                        "ALTER TABLE {t} RENAME COLUMN {} TO {}",
                        validName(f.value(0))?,
                        validName(f.value(1))?
                    ),
                    DropTable => {
                        ensure!(f.value(0) == self.view.table, "表名不匹配");
                        format!("DROP TABLE {t}")
                    }
                    DropIndex => {
                        ensure!(
                            self.db
                                .as_ref()
                                .unwrap()
                                .hasIndex(&self.view.table, f.value(0))?,
                            "索引不存在或不属于所选表"
                        );
                        format!("DROP INDEX {}", validName(f.value(0))?)
                    }
                    Table => {
                        let mut columns =
                            vec![format!("{} INTEGER PRIMARY KEY", validName(f.value(1))?)];
                        if !f.value(2).trim().is_empty() {
                            for entry in f.value(2).split([',', '，']) {
                                let (name, ty) = entry
                                    .trim()
                                    .split_once(char::is_whitespace)
                                    .context("按“列名 类型”填写，例如 title TEXT")?;
                                columns.push(columnDefinition(name, ty)?);
                            }
                        }
                        for pair in f.fields[3..].as_chunks::<2>().0 {
                            columns.push(columnDefinition(&pair[0].1, &pair[1].1)?);
                        }
                        format!(
                            "CREATE TABLE {} ({})",
                            validName(f.value(0))?,
                            columns.join(", ")
                        )
                    }
                    Column => {
                        ensure!(
                            self.mode() == Mode::Full
                                || !["rowid", "_rowid_", "oid"]
                                    .iter()
                                    .any(|id| f.value(0).eq_ignore_ascii_case(id)),
                            "安全模式禁止遮蔽 SQLite 行号"
                        );
                        let mut sql = format!(
                            "ALTER TABLE {t} ADD COLUMN {}",
                            columnDefinition(f.value(0), f.value(1))?
                        );
                        if let Some((_, parent)) = f.fields.get(2)
                            && !parent.is_empty()
                        {
                            ensure!(
                                self.mode() == Mode::Full
                                    && self
                                        .objects
                                        .iter()
                                        .any(|o| o.kind == "table" && o.name == *parent)
                                    && self
                                        .db
                                        .as_ref()
                                        .context("请打开数据库")?
                                        .singlePrimaryKey(parent)?,
                                "请选择带单列主键的普通表"
                            );
                            sql.push_str(&format!(" REFERENCES {}", quote(parent)));
                        }
                        sql
                    }
                    Index => {
                        let first = &self.grid.columns[self.col].name;
                        let mut cols = quote(first);
                        let second = f.value(1);
                        if !second.is_empty() {
                            ensure!(
                                first != second
                                    && self.grid.columns.iter().any(|c| c.name == second),
                                "请选择不同的已有列"
                            );
                            cols.push_str(&format!(", {}", quote(second)));
                        }
                        let unique = match f.fields.get(2).map(|v| v.1.as_str()) {
                            None | Some("0") => "",
                            Some("1") if self.mode() == Mode::Full => "UNIQUE ",
                            _ => bail!("唯一约束仅完全放行可设置，请填写 0 或 1"),
                        };
                        format!(
                            "CREATE {unique}INDEX {} ON {t} ({cols})",
                            validName(f.value(0))?
                        )
                    }
                    Write => f.value(0).into(),
                    _ => bail!("无效操作"),
                };
                let kind = if matches!(
                    f.action,
                    Write | RenameTable | RenameColumn | DropTable | DropIndex
                ) {
                    Kind::Raw
                } else if f.action == Column {
                    Kind::Column(self.view.table.clone())
                } else {
                    Kind::Schema
                };
                (sql.clone(), format!("{sql}\n{}", f.note), kind)
            }
        };
        Ok(Change {
            parts: vec![],
            sql,
            args,
            title,
            kind,
            affected: None,
            target: if f.action == Delete {
                Some(RowTarget {
                    table: self.view.table.clone(),
                    keys: self.grid.keys[self.row].clone(),
                    column: None,
                })
            } else {
                None
            },
        })
    }
}
