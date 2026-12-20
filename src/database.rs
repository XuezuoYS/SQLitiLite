use crate::{backup, safety};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{
    Connection, OpenFlags,
    hooks::{AuthAction as A, AuthContext, Authorization},
    limits::Limit,
    params_from_iter,
    types::{Value, ValueRef},
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};

pub const PAGE_SIZES: [usize; 4] = [10, 20, 50, 100];
const BUDGET: i64 = 64 * 1024 * 1024;
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Read,
    Safe,
    Full,
}
impl Mode {
    pub fn label(self) -> &'static str {
        match self {
            Self::Read => "只读",
            Self::Safe => "安全编辑",
            Self::Full => "完全放行",
        }
    }
}
fn rowIdName(columns: &[Column]) -> Option<&'static str> {
    ["rowid", "_rowid_", "oid"]
        .into_iter()
        .find(|k| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(k)))
}

pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}
pub fn display(v: &Value) -> String {
    match v {
        Value::Null => "NULL".into(),
        Value::Text(s) => s.clone(),
        Value::Blob(b) => format!("BLOB · {} B", b.len()),
        Value::Integer(i) => i.to_string(),
        Value::Real(x) => x.to_string(),
    }
}
// Grid widths and tooltips only need a prefix. Full values stay available for F4 and export.
pub fn preview(v: &Value) -> std::borrow::Cow<'_, str> {
    match v {
        Value::Text(t) => {
            std::borrow::Cow::Borrowed(&t[..t.floor_char_boundary(3200.min(t.len()))])
        }
        _ => std::borrow::Cow::Owned(display(v)),
    }
}
pub fn clean(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
#[derive(Default, Clone)]
pub struct Column {
    pub name: String,
    pub kind: String,
    pub pk: bool,
    pub generated: bool,
    pub origin: Option<(String, String)>,
}
#[derive(Default)]
pub struct Grid {
    pub rowidOrder: bool,
    pub marks: Vec<(usize, &'static str)>,
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
    pub keys: Vec<Vec<Value>>,
    pub keyNames: Vec<String>,
    pub more: bool,
    pub total: usize,
    pub ordinary: bool,
}
#[derive(Clone)]
pub struct Object {
    pub name: String,
    pub kind: String,
}
#[derive(Clone)]
pub struct Change {
    pub parts: Vec<Change>,
    pub sql: String,
    pub args: Vec<Value>,
    pub title: String,
    pub kind: Kind,
    pub affected: Option<u64>,
    pub target: Option<RowTarget>,
}
impl Change {
    fn steps(&self) -> &[Self] {
        if self.parts.is_empty() {
            std::slice::from_ref(self)
        } else {
            &self.parts
        }
    }
}
#[derive(Clone)]
pub struct RowTarget {
    pub table: String,
    pub keys: Vec<Value>,
    pub column: Option<usize>,
}
#[derive(Clone, PartialEq)]
pub enum Kind {
    Script,
    Row,
    Schema,
    Column(String),
    Raw,
}
#[derive(Default, Clone)]
pub struct View {
    pub table: String,
    pub page: usize,
    pub pageSize: Option<usize>,
    pub filter: String,
    pub condition: String,
    pub sort: Vec<(String, bool)>,
    pub schema: bool,
    pub query: String,
}
impl View {
    pub fn size(&self) -> usize {
        self.pageSize.unwrap_or(50)
    }
    pub fn offset(&self) -> usize {
        self.page * self.size()
    }
}
// On Unix, closing any extra file descriptor can release SQLite's process locks.
#[cfg(unix)]
type Identity = (u64, u64);
#[cfg(unix)]
fn identity(path: &Path) -> std::io::Result<Identity> {
    use std::os::unix::fs::MetadataExt;
    let meta = path.metadata()?;
    Ok((meta.dev(), meta.ino()))
}
#[cfg(not(unix))]
type Identity = same_file::Handle;
#[cfg(not(unix))]
fn identity(path: &Path) -> std::io::Result<Identity> {
    same_file::Handle::from_path(path)
}
pub struct Database {
    pub backupOnly: bool,
    pub queued: bool,
    pub path: PathBuf,
    source: Connection,
    identity: Identity,
    requiresReopen: bool,
    version: i64,
    shadow: Option<Connection>,
    pub changes: Vec<Change>,
    redo: Vec<Change>,
    pub mode: Mode,
}
fn config(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_millis(900))?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA temp_store=MEMORY; PRAGMA cache_size=-2048;")?;
    db.set_limit(Limit::SQLITE_LIMIT_LENGTH, 16 * 1024 * 1024)?;
    Ok(())
}
fn version(db: &Connection) -> Result<i64> {
    Ok(db.query_row("PRAGMA data_version", [], |r| r.get(0))?)
}
fn openWriter(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    config(&db)?;
    db.execute_batch("PRAGMA synchronous=EXTRA")?;
    let journal: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    ensure!(
        matches!(journal.as_str(), "delete" | "truncate" | "persist" | "wal"),
        "日志模式无法保护写入，已停止保存"
    );
    Ok(db)
}
fn authorize(c: AuthContext, read: bool, raw: bool) -> Authorization {
    let ok = match c.action {
        A::Read { .. } | A::Select | A::Recursive => true,
        A::Function { function_name } => {
            !["load_extension", "writefile", "readfile", "fts3_tokenizer"]
                .iter()
                .any(|f| function_name.eq_ignore_ascii_case(f))
        }
        A::Pragma { pragma_name, .. } => {
            raw && ["user_version", "application_id"]
                .iter()
                .any(|f| pragma_name.eq_ignore_ascii_case(f))
        }
        A::Insert { .. } | A::Delete { .. } | A::Update { .. } => {
            !read && (raw || c.accessor.is_none())
        }
        A::CreateTable { .. }
        | A::AlterTable { .. }
        | A::CreateIndex { .. }
        | A::Reindex { .. } => !read,
        A::CreateView { .. }
        | A::CreateTrigger { .. }
        | A::DropTrigger { .. }
        | A::DropView { .. }
        | A::DropIndex { .. }
        | A::DropTable { .. }
        | A::Analyze { .. } => raw,
        _ => false,
    };
    if ok {
        Authorization::Allow
    } else {
        Authorization::Deny
    }
}
fn restricted<T>(
    db: &mut Connection,
    read: bool,
    raw: bool,
    f: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    let begin = std::time::Instant::now();
    db.progress_handler(
        10_000,
        Some(move || begin.elapsed() > Duration::from_secs(4)),
    )?;
    db.authorizer(Some(move |c: AuthContext<'_>| authorize(c, read, raw)))?;
    let result = f(db);
    db.progress_handler(0, None::<fn() -> bool>)?;
    db.authorizer(None::<fn(AuthContext<'_>) -> Authorization>)?;
    result
}
fn apply(db: &mut Connection, c: &Change, mode: Mode) -> Result<u64> {
    if !c.parts.is_empty() {
        let mut total = 0;
        for (i, part) in c.parts.iter().enumerate() {
            total += apply(db, part, mode).with_context(|| format!("组内第 {} 项修改", i + 1))?;
        }
        return Ok(total);
    }
    if c.kind == Kind::Script {
        ensure!(mode == Mode::Full, "仅完全放行可执行脚本");
        let before = db.total_changes();
        restricted(db, false, true, |db| crate::sql::script(db, &c.sql, true))?;
        return Ok(db.total_changes() - before);
    }
    ensure!(
        mode != Mode::Read && (c.kind != Kind::Raw || mode == Mode::Full),
        "此模式不允许该操作"
    );
    let schema = match (&c.kind, mode) {
        (Kind::Column(table), Mode::Safe) => Some(safety::Schema::capture(db, Some(table))?),
        (Kind::Schema, Mode::Safe) => Some(safety::Schema::capture(db, None)?),
        _ => None,
    };
    let before = db.total_changes();
    restricted(db, false, c.kind == Kind::Raw, |db| {
        let mut stmt = db.prepare(&c.sql)?;
        ensure!(!stmt.readonly(), "请用查询窗口执行只读语句");
        let n = stmt.execute(params_from_iter(&c.args))?;
        if c.kind == Kind::Row {
            ensure!(n == 1, "无法唯一定位该行");
            if mode == Mode::Safe {
                ensure!(
                    db.total_changes() - before == 1,
                    "涉及级联或触发器，安全模式已拦截"
                )
            }
        }
        Ok(())
    })?;
    if let Some(schema) = schema {
        schema.verify(db).context("结构变更未通过兼容性检查")?;
    }
    Ok(db.total_changes() - before)
}
impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        let namedBackup = backup::isBackup(path);
        let path = path.canonicalize()?;
        let backupOnly = namedBackup || backup::isBackup(&path);
        ensure!(path.is_file(), "请选择 SQLite 文件");
        let identity = identity(&path)?;
        let source = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        config(&source)?;
        if backupOnly {
            source.execute_batch("PRAGMA query_only=ON")?;
        }
        let version = version(&source)?;
        let bytes: i64 = source.query_row(
            "SELECT page_count*page_size FROM pragma_page_count,pragma_page_size",
            [],
            |r| r.get(0),
        )?;
        let this = Self {
            backupOnly,
            queued: bytes > BUDGET,
            path,
            source,
            identity,
            requiresReopen: false,
            version,
            shadow: None,
            changes: vec![],
            redo: vec![],
            mode: Mode::Read,
        };
        this.objects()?;
        Ok(this)
    }
    fn db(&self) -> &Connection {
        self.shadow.as_ref().unwrap_or(&self.source)
    }
    pub fn objects(&self) -> Result<Vec<Object>> {
        let mut stmt=self.db().prepare("SELECT name,type FROM pragma_table_list WHERE schema='main' AND type IN ('table','view','virtual') AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY type,name COLLATE NOCASE")?;
        Ok(stmt
            .query_map([], |r| {
                Ok(Object {
                    name: r.get(0)?,
                    kind: r.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn schema(&self, table: &str) -> Result<String> {
        let mut stmt=self.db().prepare("SELECT sql FROM sqlite_schema WHERE tbl_name=? AND sql IS NOT NULL ORDER BY type='table' DESC,type,name")?;
        let ddl = stmt
            .query_map([table], |r| r.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(!ddl.is_empty(), "请选择表或视图");
        let mut summary = String::new();
        for (title, sql) in [
            (
                "列与约束",
                r#"SELECT name || '   ' || type || CASE WHEN pk>0 THEN '  PK' ELSE '' END || CASE WHEN "notnull" THEN '  NOT NULL' ELSE '' END || coalesce('  DEFAULT '||dflt_value,'') FROM pragma_table_xinfo(?) ORDER BY cid"#,
            ),
            (
                "外键",
                r#"SELECT "from"||' → '||"table"||'.'||coalesce("to",'主键')||'   DELETE '||on_delete||'   UPDATE '||on_update FROM pragma_foreign_key_list(?)"#,
            ),
            (
                "索引",
                r#"SELECT name||CASE WHEN "unique" THEN '  UNIQUE' ELSE '' END FROM pragma_index_list(?)"#,
            ),
        ] {
            let mut stmt = self.db().prepare(sql)?;
            let lines = stmt
                .query_map([table], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            if !lines.is_empty() {
                summary.push_str(&format!("{title}\n{}\n\n", lines.join("\n")));
            }
        }
        Ok(format!("{summary}SQL\n{}", ddl.join(";\n\n")))
    }
    pub fn singlePrimaryKey(&self, table: &str) -> Result<bool> {
        Ok(self.db().query_row(
            "SELECT count(*)=1 FROM pragma_table_info(?) WHERE pk>0",
            [table],
            |r| r.get(0),
        )?)
    }
    pub fn hasIndex(&self, table: &str, name: &str) -> Result<bool> {
        Ok(self.db().query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='index' AND sql IS NOT NULL AND tbl_name=? AND name=?)",[table,name],|r|r.get(0))?)
    }
    fn unchanged(&self) -> Result<()> {
        ensure!(!self.requiresReopen, "上次提交结果需核对，请重新打开数据库");
        ensure!(
            self.identity == identity(&self.path)? && version(&self.source)? == self.version,
            "文件已替换或其他连接已提交修改，请重新打开核对"
        );
        Ok(())
    }
    fn snapshot(&self) -> Result<Connection> {
        self.unchanged()?;
        ensure!(!self.queued, "大库使用待执行队列");
        let mut copy = Connection::open_in_memory()?;
        backup::copyDb(&self.source, &mut copy)?;
        self.unchanged()?;
        config(&copy)?;
        let page: i64 = copy.query_row("PRAGMA page_size", [], |r| r.get(0))?;
        copy.execute_batch(&format!("PRAGMA max_page_count={};", BUDGET / page))?;
        Ok(copy)
    }
    fn replay(&self, db: &mut Connection, ops: &[Change]) -> Result<()> {
        let original = (self.mode == Mode::Safe)
            .then(|| safety::identifiers(db))
            .transpose()?;
        for op in ops {
            let n = apply(db, op, self.mode)?;
            ensure!(
                op.affected.is_none_or(|expected| n == expected),
                "影响行数与预览不符，请核对修改"
            );
        }
        if let Some(ids) = original {
            ensure!(
                ids == safety::identifiers(db)?,
                "安全模式禁止更改库版本和应用标识"
            );
        }
        Ok(())
    }
    fn append(&mut self, mut op: Change) -> Result<()> {
        ensure!(!self.backupOnly, "备份文件仅可只读浏览");
        ensure!(self.mode != Mode::Read, "只读模式");
        self.unchanged()?;
        if self.queued {
            for step in op.steps() {
                if let Some(t) = &step.target {
                    ensure!(
                        !self.changes.iter().flat_map(Change::steps).any(|c| c
                            .target
                            .as_ref()
                            .is_some_and(|p| p.table == t.table
                                && p.keys == t.keys
                                && p.column.is_none())),
                        "此行已标记删除"
                    );
                }
                ensure!(
                    self.mode == Mode::Full || !matches!(step.kind, Kind::Raw | Kind::Script),
                    "仅完全放行可执行手写修改"
                );
                restricted(
                    &mut self.source,
                    false,
                    matches!(step.kind, Kind::Raw | Kind::Script),
                    |db| {
                        if step.kind == Kind::Script {
                            return crate::sql::script(db, &step.sql, false);
                        }
                        let stmt = db.prepare(&step.sql)?;
                        ensure!(
                            !stmt.readonly() && stmt.column_count() == 0,
                            "仅支持无结果集的单条写入"
                        );
                        ensure!(stmt.parameter_count() == step.args.len(), "参数数量不符");
                        Ok(())
                    },
                )?;
            }
            self.changes.push(op);
            return Ok(());
        }
        if self.shadow.is_none() {
            self.shadow = Some(self.snapshot()?)
        }
        let copy = self.shadow.as_mut().unwrap();
        copy.execute_batch("BEGIN")?;
        let result = apply(copy, &op, self.mode).and_then(|n| {
            copy.execute_batch("COMMIT")?;
            Ok(n)
        });
        match result {
            Ok(n) => {
                op.affected = Some(n);
                self.changes.push(op);
                Ok(())
            }
            Err(e) => {
                if !copy.is_autocommit() {
                    copy.execute_batch("ROLLBACK")?
                }
                if self.changes.is_empty() {
                    self.shadow = None
                }
                Err(e)
            }
        }
    }
    pub fn stage(&mut self, op: Change) -> Result<()> {
        self.append(op)?;
        self.redo.clear();
        Ok(())
    }
    pub fn undo(&mut self, redo: bool) -> Result<()> {
        if redo {
            let op = self.redo.last().context("没有可重做的修改")?.clone();
            self.append(op)?;
            self.redo.pop();
        } else {
            let n = self.changes.len();
            ensure!(n > 0, "没有可撤销的修改");
            self.shadow = if n == 1 || self.queued {
                None
            } else {
                let mut copy = self.snapshot()?;
                copy.execute_batch("BEGIN")?;
                self.replay(&mut copy, &self.changes[..n - 1])?;
                copy.execute_batch("COMMIT")?;
                Some(copy)
            };
            self.redo.push(self.changes.pop().unwrap());
        }
        Ok(())
    }
    pub fn switch(&mut self, mode: Mode) -> Result<()> {
        ensure!(
            !self.backupOnly || mode == Mode::Read,
            "备份文件仅可只读浏览"
        );
        ensure!(self.changes.is_empty(), "请先保存或放弃待保存修改");
        self.redo.clear();
        self.mode = mode;
        Ok(())
    }
    pub fn discard(&mut self) {
        self.shadow = None;
        self.changes.clear();
        self.redo.clear()
    }
    pub fn commit(&mut self, count: usize) -> Result<()> {
        ensure!(!self.backupOnly, "备份文件禁止写入");
        ensure!(
            !self.changes.is_empty() && self.mode != Mode::Read,
            "当前无法写入"
        );
        self.unchanged()?;
        let mut writer = openWriter(&self.path)?;
        writer.execute_batch("BEGIN IMMEDIATE")?;
        // A failed save drops the connection, rolling the transaction back.
        self.unchanged()?;
        backup::create(&self.source, &self.path, count).context("备份失败，未写入")?;
        self.unchanged()?;
        #[cfg(test)]
        crate::tests::saveCheckpoint("backupReady")?;
        #[cfg(test)]
        if crate::tests::LIMIT_PAGES.replace(false) {
            writer.execute_batch("PRAGMA max_page_count=1")?;
        }
        self.replay(&mut writer, &self.changes)
            .context("修改未提交，已保留原库备份")?;
        if self.mode == Mode::Safe {
            safety::foreignKeys(&writer).context("安全模式已停止提交，原库备份已保留")?;
        }
        #[cfg(test)]
        crate::tests::saveCheckpoint("beforeCommit")?;
        // BEGIN IMMEDIATE excludes other writers. After a cache spill even our
        // own reader can be locked out, so only recheck the path here.
        ensure!(
            self.identity == identity(&self.path)?,
            "文件已替换，请重新打开核对"
        );
        if let Err(e) = writer.execute_batch("COMMIT") {
            if !writer.is_autocommit() && writer.execute_batch("ROLLBACK").is_ok() {
                return Err(e).context("提交出错，已回滚并保留备份");
            }
            self.requiresReopen = true;
            return Err(e).context("提交结果不明，已保留备份。请重新打开核对，勿重复提交");
        }
        #[cfg(test)]
        crate::tests::saveCheckpoint("afterCommit")?;
        self.requiresReopen = true;
        self.discard();
        self.version = version(&self.source).context("已提交，请重新打开核对")?;
        self.queued = self
            .source
            .query_row(
                "SELECT page_count*page_size > ? FROM pragma_page_count,pragma_page_size",
                [BUDGET],
                |r| r.get(0),
            )
            .context("已提交，刷新失败，请重新打开核对")?;
        self.requiresReopen = false;
        Ok(())
    }
    pub fn exportDb(&self, preview: bool) -> Result<&Connection> {
        ensure!(
            !preview || !self.queued || self.changes.is_empty(),
            "大库修改尚未执行，请选磁盘数据，或保存后再导出"
        );
        Ok(if preview { self.db() } else { &self.source })
    }
    pub fn interrupt(&self) -> rusqlite::InterruptHandle {
        self.db().get_interrupt_handle()
    }
    pub fn readBlob(
        &self,
        table: &str,
        column: &str,
        keys: &[String],
        values: &[Value],
    ) -> Result<Vec<u8>> {
        self.unchanged()?;
        ensure!(
            !keys.is_empty() && keys.len() == values.len(),
            "缺少唯一行标识"
        );
        let condition = keys
            .iter()
            .map(|k| format!("{} IS ?", quote(k)))
            .collect::<Vec<_>>()
            .join(" AND ");
        let sql = format!(
            "SELECT {} FROM main.{} WHERE {condition}",
            quote(column),
            quote(table)
        );
        let bytes = self
            .db()
            .query_row(&sql, params_from_iter(values), |r| r.get(0))?;
        self.unchanged()?;
        Ok(bytes)
    }
    pub fn columns(&self, table: &str) -> Result<Vec<Column>> {
        let mut stmt = self.db().prepare(
            "SELECT name,type,pk,hidden FROM pragma_table_xinfo(?) WHERE hidden!=1 ORDER BY cid",
        )?;
        Ok(stmt
            .query_map([table], |r| {
                Ok(Column {
                    name: r.get(0)?,
                    kind: r.get(1)?,
                    pk: r.get::<_, i64>(2)? > 0,
                    generated: r.get::<_, i64>(3)? > 0,
                    origin: None,
                })
            })?
            .collect::<rusqlite::Result<_>>()?)
    }
    fn tableKind(&self, table: &str) -> rusqlite::Result<(bool, bool)> {
        self.db().query_row(
            "SELECT type='table',wr FROM pragma_table_list WHERE schema='main' AND name=?",
            [table],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    }
    // Find the position in the same unfiltered order used by read(). A rowid is
    // a key, not a row number: deleted rows and negative ids leave gaps.
    pub fn locateRow(
        &self,
        table: &str,
        columns: &[Column],
        fields: &[(&str, &Value)],
    ) -> Result<Option<usize>> {
        if fields.is_empty() {
            return Ok(None);
        }
        let db = self.db();
        let (ordinary, wr) = self.tableKind(table)?;
        if !ordinary {
            return Ok(None);
        }
        let source = format!("main.{}", quote(table));
        // Row-value IS compares NULLs and avoids deeply nested AND on wide tables.
        let names = fields
            .iter()
            .map(|(name, _)| format!("{} COLLATE BINARY", quote(name)))
            .collect::<Vec<_>>()
            .join(",");
        let params = vec!["?"; fields.len()].join(",");
        let predicate = format!("({names}) IS ({params})");
        let rowid = rowIdName(columns).filter(|_| !wr);
        let sql = if let Some(id) = rowid {
            format!("SELECT {id} FROM {source} WHERE {predicate} LIMIT 2")
        } else {
            // WITHOUT ROWID tables are scanned in primary-key order. Keep the
            // predicate outside the numbering step so it cannot reorder rows.
            format!(
                "SELECT pos FROM (SELECT row_number() OVER () - 1 AS pos,
                ({predicate}) AS hit FROM {source} NOT INDEXED) WHERE hit LIMIT 2"
            )
        };
        let mut stmt = db.prepare(&sql)?;
        let mut rows = stmt.query(params_from_iter(fields.iter().map(|(_, value)| value)))?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let key: i64 = row.get(0)?;
        if rows.next()?.is_some() {
            return Ok(None);
        }
        let index = if let Some(id) = rowid {
            db.query_row(
                &format!("SELECT count(*) FROM {source} WHERE {id} < ?"),
                [key],
                |r| r.get(0),
            )?
        } else {
            key
        };
        Ok(Some(index.try_into()?))
    }
    pub fn read(
        &mut self,
        v: &View,
        boundary: Option<(i64, bool)>,
        knownTotal: Option<usize>,
    ) -> Result<Grid> {
        if !v.query.is_empty() {
            let db = self.shadow.as_mut().unwrap_or(&mut self.source);
            return restricted(db, true, false, |db| {
                fetch(
                    db,
                    &v.query,
                    vec![],
                    Grid::default(),
                    v.offset(),
                    v.size(),
                    knownTotal,
                )
            });
        }
        if v.table.is_empty() {
            return Ok(Grid::default());
        }
        let db = self.db();
        if v.schema {
            return fetch(
                db,
                "SELECT name AS 字段,type AS 类型,\"notnull\" AS 非空,dflt_value AS 默认值,pk AS 主键,hidden AS 生成列 FROM pragma_table_xinfo(?) ORDER BY cid",
                vec![Value::Text(v.table.clone())],
                Grid::default(),
                v.offset(),
                v.size(),
                knownTotal,
            );
        }
        let columns = self.columns(&v.table)?;
        ensure!(!columns.is_empty(), "没有可显示的列");
        let (ordinary, wr) = self.tableKind(&v.table)?;
        let mut keyNames = vec![];
        if ordinary {
            if wr {
                keyNames = columns
                    .iter()
                    .filter(|c| c.pk)
                    .map(|c| c.name.clone())
                    .collect()
            } else if let Some(id) = rowIdName(&columns) {
                keyNames.push(id.into())
            }
        }
        let (clause, mut args) = v.whereClause(&columns)?;
        // SQLite can get a blob's size without materializing the payload.
        let projection = if ordinary {
            columns.iter().map(|c| {
                let field=quote(&c.name);
                format!("CASE WHEN typeof({field})='blob' AND length({field})>65536 THEN printf('[BLOB · %d B · 仅预览]',length({field})) ELSE {field} END")
            }).collect::<Vec<_>>().join(",")
        } else {
            "*".to_owned()
        };
        let mut sql = format!(
            "SELECT {}{projection} FROM main.{}",
            keyNames
                .iter()
                .map(|k| format!("{},", quote(k)))
                .collect::<String>(),
            quote(&v.table)
        );
        sql.push_str(&clause);
        v.validateOrder(&columns)?;
        // Count the filtered set before adding a rowid boundary. Reuse it across pages.
        let count = |db: &Connection| -> Result<usize> {
            let n: i64 = db.query_row(
                &format!("SELECT count(*) FROM main.{}{clause}", quote(&v.table)),
                params_from_iter(&args),
                |r| r.get(0),
            )?;
            Ok(n.try_into()?)
        };
        let total = match knownTotal {
            Some(n) => n,
            None if ordinary => count(db)?,
            // A view may contain an unbounded recursive query.
            None => restricted(
                self.shadow.as_mut().unwrap_or(&mut self.source),
                true,
                false,
                count,
            )?,
        };
        let db = self.db();
        // Only an unshadowed rowid has a unique integer order independent of collation.
        // INTEGER PRIMARY KEY DESC and composite keys can have a separate PK index.
        let byAlias = if let [(name, _)] = v.sort.as_slice() {
            ordinary
                && !wr
                && columns
                    .iter()
                    .find(|c| &c.name == name)
                    .is_some_and(|c| c.pk && c.kind.eq_ignore_ascii_case("INTEGER"))
                && db.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM pragma_index_list(?) WHERE origin='pk')",
                    [&v.table],
                    |r| r.get::<_, bool>(0),
                )?
        } else {
            false
        };
        let rowidOrder = ordinary && !wr && !keyNames.is_empty() && (v.sort.is_empty() || byAlias);
        let descending = v.sort.first().is_some_and(|(_, d)| *d);
        let mut reverse = false;
        let mut offset = v.offset();
        if rowidOrder {
            let id = quote(&keyNames[0]);
            if let Some((key, next)) = boundary {
                sql.push_str(if clause.is_empty() {
                    " WHERE "
                } else {
                    " AND "
                });
                sql.push_str(&id);
                sql.push_str(if next != descending { " > ?" } else { " < ?" });
                args.push(Value::Integer(key));
                reverse = !next;
                offset = 0;
            }
            sql.push_str(&format!(
                " ORDER BY {id} {}",
                if reverse != descending { "DESC" } else { "ASC" }
            ));
        } else if !v.sort.is_empty() {
            sql.push_str(" ORDER BY ");
            sql.push_str(&v.ordering());
        }
        sql.push_str(&format!(" LIMIT {} OFFSET {offset}", v.size() + 1));
        let mut grid = fetch(
            db,
            &sql,
            args,
            Grid {
                rowidOrder,
                columns,
                keyNames,
                ordinary,
                ..Default::default()
            },
            0,
            v.size(),
            Some(total),
        )?;
        if reverse {
            grid.rows.reverse();
            grid.keys.reverse();
            grid.more = true;
        }
        if !grid.more {
            grid.total = v.offset() + grid.rows.len();
        }
        if self.queued {
            for c in self.changes.iter().flat_map(Change::steps) {
                if let Some(t) = &c.target
                    && t.table == v.table
                    && let Some(i) = grid.keys.iter().position(|k| *k == t.keys)
                {
                    let mark = if let Some(j) = t.column {
                        if let Some(cell) = grid.rows[i].get_mut(j) {
                            *cell = c.args[0].clone();
                        }
                        "~"
                    } else {
                        "-"
                    };
                    grid.marks.retain(|(row, _)| *row != i);
                    grid.marks.push((i, mark));
                }
            }
        }
        Ok(grid)
    }
}
fn fetch(
    db: &Connection,
    sql: &str,
    args: Vec<Value>,
    mut grid: Grid,
    skip: usize,
    size: usize,
    knownTotal: Option<usize>,
) -> Result<Grid> {
    let mut stmt = db.prepare(sql)?;
    ensure!(
        stmt.readonly() && stmt.column_count() > 0,
        "这里只能查询，请用完全放行模式暂存写入"
    );
    if grid.columns.is_empty() {
        grid.columns = stmt
            .columns_with_metadata()
            .map(|column| Column {
                name: column.name().to_owned(),
                origin: column
                    .table_name()
                    .zip(column.origin_name())
                    .filter(|_| column.database_name() == Some("main"))
                    .map(|(table, name)| (table.to_owned(), name.to_owned())),
                ..Default::default()
            })
            .collect()
    }
    let mut rows = stmt.query(params_from_iter(args))?;
    let mut used = 0;
    for _ in 0..skip {
        if rows.next()?.is_none() {
            return Ok(grid);
        }
    }
    while let Some(r) = rows.next()? {
        if grid.rows.len() == size {
            grid.more = true;
            break;
        }
        let mut values = Vec::with_capacity(grid.keyNames.len() + grid.columns.len());
        for i in 0..grid.keyNames.len() + grid.columns.len() {
            let value = match r.get_ref(i)? {
                ValueRef::Blob(b) if b.len() > 65536 && i >= grid.keyNames.len() => {
                    Value::Text(format!("[BLOB · {} B · 仅预览]", b.len()))
                }
                ValueRef::Text(t) => {
                    used += t.len();
                    Value::Text(std::str::from_utf8(t)?.into())
                }
                ValueRef::Blob(b) => {
                    used += b.len();
                    Value::Blob(b.into())
                }
                _ => r.get::<_, Value>(i)?,
            };
            if used > 16 * 1024 * 1024 {
                bail!("本页内容超过 16 MiB，请用 SQL 选择较小的字段范围")
            }
            values.push(value)
        }
        // Keep wide row allocations in the grid, never in the single-key vector.
        let keys = values.drain(..grid.keyNames.len()).collect();
        grid.keys.push(keys);
        grid.rows.push(values);
    }
    // Arbitrary SQL (including PRAGMA and EXPLAIN) cannot always be wrapped in COUNT.
    // Step the same statement without retaining values beyond this page.
    grid.total = if let Some(total) = knownTotal {
        total
    } else {
        let mut total = skip + grid.rows.len();
        if grid.more {
            total += 1;
            while rows.next()?.is_some() {
                total += 1;
            }
        }
        total
    };
    Ok(grid)
}

#[cfg(test)]
#[test]
fn deepPageUsesIndex() -> Result<()> {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::Relaxed},
    };
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("deep.db");
    Connection::open(&path)?.execute_batch(
        "CREATE TABLE t(v TEXT);
         WITH RECURSIVE seq(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM seq WHERE i<100000)
         INSERT INTO t SELECT printf('item%d',i) FROM seq;",
    )?;
    let mut db = Database::open(&path)?;
    let view = View {
        table: "t".into(),
        page: 1800,
        ..Default::default()
    };
    let ticks = Arc::new(AtomicUsize::new(0));
    let count = ticks.clone();
    db.source.progress_handler(
        100,
        Some(move || {
            count.fetch_add(1, Relaxed);
            false
        }),
    )?;
    let offset = db.read(&view, None, None)?;
    let full = ticks.swap(0, Relaxed);
    let seek = db.read(&view, Some((90_000, true)), Some(offset.total))?;
    let indexed = ticks.load(Relaxed);
    assert_eq!(offset.rows, seek.rows);
    assert_eq!(offset.keys, seek.keys);
    eprintln!("SQLite progress callbacks per 100 instructions: OFFSET={full}, rowid={indexed}");
    assert!(indexed * 10 < full);
    Ok(())
}
