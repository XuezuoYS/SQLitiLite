use crate::{backup, database::*, settings};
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
    Edit,
    Inspect,
    Structure,
    RenameTable,
    RenameColumn,
    DropTable,
    DropColumn,
    DropIndex,
    RestorePick,
    RestoreCheck,
    RestoreConfirm,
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
    target: Option<PathBuf>,
    pub choices: Vec<String>,
    sources: Vec<(PathBuf, String)>,
    pub restore: Option<backup::Restore>,
    pub action: Action,
    pub title: String,
    pub note: String,
    pub fields: Vec<(String, String)>,
    pub focus: usize,
    pub initial: bool,
    pub offset: usize,
}
impl Form {
    fn new(action: Action, title: &str, note: &str) -> Self {
        Self {
            target: None,
            choices: Vec::new(),
            sources: Vec::new(),
            restore: None,
            action,
            title: title.into(),
            note: note.into(),
            fields: vec![],
            focus: 0,
            initial: true,
            offset: 0,
        }
    }
    fn field(&mut self, name: &str, value: &str) {
        self.fields.push((name.into(), value.into()))
    }
    fn value(&self, i: usize) -> &str {
        &self.fields[i].1
    }
    pub fn accept(&self) -> &'static str {
        match self.action {
            Review | RestoreCheck | RestorePick | Create => "下一步",
            CreateConfirm => "确认创建",
            Settings => "保存设置",
            Structure if !self.choices.is_empty() => "下一步",
            RestoreConfirm => "确认恢复",
            RenameTable | RenameColumn | DropColumn | DropTable | DropIndex => "暂存修改",
            Confirm => "确认写入",
            Edit | Insert | Delete | Table | Column | Index | Write => "暂存修改",
            Quit => "放弃并退出",
            Discard => "放弃修改",
            Query => "运行查询",
            Recent => "载入查询",
            Open => "打开文件",
            _ => "确定",
        }
    }
}
#[derive(Default)]
pub struct Session {
    pub job: Option<crate::worker::Job>,
    pub db: Option<Database>,
    pub objects: Vec<Object>,
    pub view: View,
    pub grid: Grid,
    pub row: usize,
    pub col: usize,
    pub form: Option<Form>,
    pub message: String,
    pub error: String,
    pub backups: usize,
    pub quit: bool,
    config: Option<PathBuf>,
    recent: Vec<String>,
    draft: Option<Form>,
    pub revision: u64,
}
fn parse(s: &str) -> Result<Value> {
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
fn editText(v: &Value) -> String {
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
        ensure!(self.pending() == 0, "请先保存或放弃修改");
        let db = Database::open(path)?;
        if let Err(e) = self.reloadSettings() {
            self.message = format!("{e:#}");
        }
        self.db = Some(db);
        self.view = View::default();
        self.form = None;
        self.recent.clear();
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
                table: self
                    .objects
                    .first()
                    .map(|x| x.name.clone())
                    .unwrap_or_default(),
                ..Default::default()
            };
        }
        self.grid = Grid::default();
        self.row = 0;
        self.col = 0;
        self.load(self.view.clone())
    }
    fn load(&mut self, v: View) -> Result<()> {
        self.loadPage(v, None)
    }
    fn loadPage(&mut self, mut v: View, boundary: Option<(i64, bool)>) -> Result<()> {
        let db = self.db.as_mut().context("请先打开文件")?;
        let mut grid = db.read(&v, boundary)?;
        if grid.rows.is_empty() && v.page > 0 {
            v.page -= 1;
            grid = db.read(&v, None)?;
        }
        self.view = v;
        self.grid = grid;
        self.row = 0;
        self.col = 0;
        self.revision += 1;
        Ok(())
    }
    pub fn select(&mut self, index: usize) -> Result<()> {
        let table = self.objects.get(index).context("没有数据表")?.name.clone();
        self.load(View {
            table,
            ..Default::default()
        })
    }
    pub fn tab(&mut self, schema: bool) -> Result<()> {
        self.load(View {
            table: self.view.table.clone(),
            schema,
            ..Default::default()
        })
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
        self.loadPage(v, boundary)?;
        self.col = col.min(self.grid.columns.len().saturating_sub(1));
        Ok(())
    }
    pub fn sort(&mut self, i: usize) -> Result<()> {
        ensure!(
            !self.view.schema && self.view.query.is_empty(),
            "仅数据表支持点击排序"
        );
        let mut v = self.view.clone();
        v.sort = Some((i, v.sort == Some((i, false))));
        v.page = 0;
        self.load(v)
    }
    pub fn history(&mut self, redo: bool) -> Result<()> {
        self.db.as_mut().context("请先打开文件")?.undo(redo)?;
        self.refresh()
    }
    pub fn requestQuit(&mut self) {
        if self.pending() > 0 {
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
            if matches!(a, Settings | Review | RestorePick) {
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
                ensure!(self.pending() == 0, "请先保存或放弃修改");
                return Ok(field(
                    "1 / 2    新建数据库",
                    "输入新文件的路径，例如 notes.db。不会覆盖已有文件。",
                    "文件路径",
                    "",
                ));
            }
            Open => {
                ensure!(self.pending() == 0, "请先保存或放弃修改");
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
                    "Ctrl+O  打开文件     Ctrl+K  新建库\nF2  编辑模式     F3  筛选     Ctrl+L  最近查询\nF4  查看或编辑     F5  管理结构     F6  查询 SQL     F7  暂存 SQL\nF8  新建表     F9  追加列     F10  索引\nAlt+S  结构 / 数据     Ctrl+N  新增行     Ctrl+E  复制行     Del  删除行\nCtrl+Z / Y  撤销 / 重做     Ctrl+S  核对保存\nCtrl+B  备份设置     Ctrl+R  恢复备份\nCtrl+D  放弃修改     Ctrl+Q  退出\n终端用 Tab 切换区域或字段，空格排序，PgUp / PgDn 翻页。",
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
            Edit | Delete | Insert | Duplicate | Write | Column | Table | Index
        ) {
            ensure!(db.mode != Mode::Read, "只读模式，按 F2 切换编辑模式")
        }
        if matches!(a, Edit | Delete | Insert | Duplicate | Column | Index) {
            ensure!(
                self.grid.ordinary && !self.view.schema && self.view.query.is_empty(),
                "请先选中普通表的数据页"
            );
        }
        let typed = "NULL 表示空值。数字自动识别，text: 强制文本，hex: 输入二进制。";
        Ok(match a {
            RestorePick => {
                ensure!(
                    db.mode == Mode::Full && db.changes.is_empty(),
                    "请先保存或放弃修改，再切到完全放行模式恢复"
                );
                let slots = backup::inventory(&db.path)?.slots;
                ensure!(!slots.is_empty(), "当前数据库还没有本程序管理的备份");
                let mut f = field(
                    "从备份恢复",
                    "选择要恢复的备份，序号越小越新。",
                    "备份序号",
                    "1",
                );
                f.choices = slots
                    .iter()
                    .map(|(path, _)| {
                        path.file_name()
                            .unwrap_or_default()
                            .to_string_lossy()
                            .into_owned()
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
                    "删除列会丢失该列的所有数据。改名会影响依赖原列名的程序。",
                    "原列名",
                    if self.grid.ordinary {
                        self.grid
                            .columns
                            .get(self.col)
                            .map_or("", |c| c.name.as_str())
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
                ensure!(self.pending() == 0, "请先保存或放弃修改");
                field(
                    "编辑模式",
                    "1  只读    2  安全编辑    3  完全放行\n完全放行允许破坏性 SQL。所有修改仍需两次确认。",
                    "选择模式",
                    &(db.mode as u8 + 1).to_string(),
                )
            }
            Filter => field(
                "筛选数据",
                "匹配任意字段。清空后显示全部。",
                "搜索内容",
                &self.view.filter,
            ),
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
                "每次一条只读查询，结果分页显示。Ctrl+L 查看最近查询。",
                "SQL",
                &if let Some(sql) = self.recent.first() {
                    sql.clone()
                } else if self.view.table.is_empty() {
                    "SELECT name, type FROM sqlite_schema".into()
                } else {
                    format!("SELECT * FROM {}", quote(&self.view.table))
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
                        !matches!(&r[self.col],Value::Text(s) if s.ends_with("· 仅预览]")),
                        "此字段过大，无法直接编辑"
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
                            !matches!(v,Value::Text(t) if t.ends_with("· 仅预览]")),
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
                    "请确认不会与原程序未来的表名冲突。\n可选列用逗号分隔，例如 title TEXT, price REAL。",
                    "表名",
                    "",
                );
                f.field("整数主键", "id");
                f.field("其他可空列（可留空）", "");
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
                f
            }
            Index => {
                ensure!(self.col < self.grid.columns.len(), "请选择列");
                field(
                    "新建非唯一索引",
                    "索引会占用空间，写入可能变慢。",
                    &format!("索引名 · {}", self.grid.columns[self.col].name),
                    "",
                )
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
        self.grid
            .keyNames
            .iter()
            .zip(&self.grid.keys[self.row])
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
            if f.action != RestoreConfirm && (f.action != Confirm || self.pending() > 0) {
                self.form = Some(f)
            }
        }
    }
    fn accept(&mut self, f: &Form) -> Result<()> {
        if matches!(f.action, Confirm | RestoreConfirm)
            && let Some(path) = &self.config
        {
            ensure!(
                settings::load(path)? == self.backups,
                "全局备份代数已变更，请取消并重新核对"
            );
        }
        match f.action {
            Create => {
                ensure!(self.pending() == 0, "请先保存或放弃修改");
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
                ensure!(self.pending() == 0, "请先保存或放弃修改");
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
            RestorePick => {
                let index = f
                    .value(0)
                    .trim()
                    .parse::<usize>()?
                    .checked_sub(1)
                    .context("序号从 1 开始")?;
                ensure!(
                    backup::inventory(&db.path)?.slots == f.sources,
                    "备份列表已变化，请重新打开"
                );
                let (path, hash) = f.sources.get(index).cloned().context("备份序号无效")?;
                let mut next = Form::new(
                    RestoreCheck,
                    "1 / 2    核对恢复来源",
                    &format!(
                        "将用以下备份替换当前数据库的所有表和数据。\n{}\n\n校验值   {}\n\n请先关闭其他使用此数据库的程序。",
                        path.display(),
                        hash
                    ),
                );
                next.restore = Some(backup::Restore { path, hash });
                self.form = Some(next)
            }
            RestoreCheck => {
                let plan = f.restore.as_ref().context("未选中备份")?;
                let mut next = Form::new(
                    RestoreConfirm,
                    "2 / 2    确认整库恢复",
                    &format!(
                        "来源\n{}\n\n覆盖目标\n{}\n\n覆盖前将备份当前库至\n{}\n保留 {} 代。恢复成功后回到只读模式。",
                        plan.path.display(),
                        db.path.display(),
                        backup::destination(&db.path, self.backups, 1).display(),
                        self.backups
                    ),
                );
                next.restore = Some(plan.clone());
                self.form = Some(next)
            }
            RestoreConfirm => {
                let path = db.path.clone();
                db.restore(f.restore.as_ref().context("未选中备份")?, self.backups)?;
                self.open(&path)?;
                self.message = "已恢复并校验，当前为只读模式".into()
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
            Query | Filter => {
                let mut v = View {
                    table: self.view.table.clone(),
                    ..Default::default()
                };
                if f.action == Filter {
                    v.filter = f.value(0).into()
                } else {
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
                let op = self.operation(f)?;
                self.db.as_mut().unwrap().stage(op)?;
                self.view.query.clear();
                let (row, col) = (self.row, self.col);
                if let Err(e) = self.refresh() {
                    self.error = format!("已暂存，但刷新失败：{e}");
                    return Ok(());
                }
                if matches!(f.action, Edit | Delete) {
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
            Edit | Delete => {
                let keys = self
                    .grid
                    .keyNames
                    .iter()
                    .map(|k| format!("{} IS ?", quote(k)))
                    .collect::<Vec<_>>()
                    .join(" AND ");
                let (base, title) = if f.action == Edit {
                    let c = &self.grid.columns[self.col];
                    ensure!(
                        !c.generated && (!c.pk || self.mode() == Mode::Full),
                        "受保护的字段"
                    );
                    let old = &self.grid.rows[self.row][self.col];
                    let v = parse(f.value(0))?;
                    ensure!(old != &v, "值没有变化");
                    args.push(v);
                    (
                        format!("UPDATE OR ABORT {t} SET {} = ?", quote(&c.name)),
                        format!(
                            "修改 {t}.{} · {}  {:?} → {:?}",
                            c.name,
                            self.keyLabel(),
                            old,
                            args[0]
                        ),
                    )
                } else {
                    (
                        format!("DELETE FROM {t}"),
                        format!("删除 {t} · {}", self.keyLabel()),
                    )
                };
                args.extend(self.grid.keys[self.row].clone());
                (format!("{base} WHERE {keys}"), title, Kind::Row)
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
                    DropColumn => format!("ALTER TABLE {t} DROP COLUMN {}", validName(f.value(0))?),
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
                        format!(
                            "ALTER TABLE {t} ADD COLUMN {}",
                            columnDefinition(f.value(0), f.value(1))?
                        )
                    }
                    Index => format!(
                        "CREATE INDEX {} ON {t} ({})",
                        validName(f.value(0))?,
                        quote(&self.grid.columns[self.col].name)
                    ),
                    Write => f.value(0).into(),
                    _ => bail!("无效操作"),
                };
                let kind = if matches!(
                    f.action,
                    Write | RenameTable | RenameColumn | DropTable | DropColumn | DropIndex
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
            sql,
            args,
            title,
            kind,
            affected: None,
            target: if matches!(f.action, Edit | Delete) {
                Some(RowTarget {
                    table: self.view.table.clone(),
                    keys: self.grid.keys[self.row].clone(),
                    column: (f.action == Edit).then_some(self.col),
                })
            } else {
                None
            },
        })
    }
}
