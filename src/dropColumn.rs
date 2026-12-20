use crate::{
    database::{Change, Database, Kind, Mode, quote},
    sql::tokens,
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::{Connection, types::Value};

// Split only the outer list. Keep the original spelling, comments and table options.
fn definitions(sql: &str) -> Result<(&str, Vec<&str>, &str)> {
    ensure!(sql.len() <= 256 * 1024, "建表语句过长，无法安全分析");
    let mut fields = Vec::new();
    let mut offset = 0;
    let (mut depth, mut start, mut head) = (0, 0, "");
    for (word, _) in tokens(sql) {
        let pos = offset;
        offset += word.len();
        match word {
            "(" => {
                if depth == 0 {
                    start = pos + 1;
                    head = &sql[..start];
                }
                depth += 1;
            }
            "," | ")" if depth == 1 => {
                fields.push(&sql[start..pos]);
                if word == ")" {
                    return Ok((head, fields, &sql[pos..]));
                }
                start = pos + 1;
            }
            ")" => depth -= 1,
            _ => {}
        }
    }
    bail!("无法识别建表语句")
}

fn ddl(db: &Connection, name: &str, kind: &str) -> Result<String> {
    Ok(db.query_row(
        "SELECT sql FROM main.sqlite_schema WHERE name=? AND type=?",
        [name, kind],
        |r| r.get(0),
    )?)
}

fn raw(sql: String) -> Change {
    Change {
        parts: vec![],
        sql,
        args: vec![],
        title: String::new(),
        kind: Kind::Raw,
        affected: None,
        target: None,
    }
}

fn checkReferences(db: &Connection, table: &str, column: &str, rebuild: bool) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT t.name, f.[from], f.[to], f.on_delete FROM pragma_table_list t
         JOIN pragma_foreign_key_list(t.name) f WHERE t.schema='main' AND t.type='table'
         AND f.[table]=? COLLATE NOCASE",
    )?;
    let mut rows = stmt.query([table])?;
    while let Some(row) = rows.next()? {
        let child: String = row.get(0)?;
        let from: String = row.get(1)?;
        let to: Option<String> = row.get(2)?;
        let action: String = row.get(3)?;
        ensure!(
            !to.is_some_and(|c| c.eq_ignore_ascii_case(column))
                && !(child == table && from.eq_ignore_ascii_case(column))
                && !(rebuild && (child != table || action != "NO ACTION")),
            "外键 {child}.{from} 引用了 {table}，请先处理外键"
        );
    }
    let mut stmt = db.prepare(
        "SELECT name,tbl_name,sql FROM main.sqlite_schema WHERE type IN ('view','trigger')",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let owner: String = row.get(1)?;
        let sql: String = row.get(2)?;
        let mentions = |name: &str| {
            let quoted = quote(name);
            let tick = format!("`{}`", name.replace('`', "``"));
            let bracket = format!("[{name}]");
            let single = format!("'{}'", name.replace("'", "''"));
            sql.len() > 256 * 1024
                || tokens(&sql).any(|(word, _)| {
                    [name, &quoted, &tick, &bracket, &single]
                        .iter()
                        .any(|n| word.eq_ignore_ascii_case(n))
                })
        };
        ensure!(
            !((owner == table || mentions(table)) && (rebuild || mentions(column))),
            "视图或触发器 {name} 可能依赖此列，请先核对并处理"
        );
    }
    Ok(())
}

fn replacementTable(
    original: &str,
    marked: &str,
    marker: &str,
    id: usize,
    count: usize,
) -> Result<(Option<String>, Vec<String>)> {
    let (head, fields, tail) = definitions(original)?;
    let (_, changed, _) = definitions(marked)?;
    ensure!(
        fields.len() == changed.len() && fields.len() >= count && changed[id].contains(marker),
        "无法安全定位列定义"
    );
    let mut removed = vec![];
    let mut keep = vec![];
    let mut rebuild = false;
    for (i, field) in fields.iter().enumerate() {
        if i == id {
            let has = |key: &str| tokens(field).any(|(w, _)| w.eq_ignore_ascii_case(key));
            ensure!(!has("REFERENCES"), "此列有外键，请先处理外键");
            rebuild = has("UNIQUE");
            if rebuild || has("CHECK") || has("NOT") {
                removed.push(field.trim().to_owned());
            }
        } else if changed[i].contains(marker) {
            ensure!(
                i >= count,
                "其他列的定义依赖此列，请先处理 {}",
                field.trim()
            );
            ensure!(
                !tokens(field).any(|(w, _)| w.eq_ignore_ascii_case("FOREIGN")),
                "请先处理外键 {}",
                field.trim()
            );
            removed.push(field.trim().to_owned());
            rebuild = true;
        } else {
            keep.push(*field);
        }
    }
    Ok((
        rebuild.then(|| format!("{head}{}{tail}", keep.join(","))),
        removed,
    ))
}

impl Database {
    pub fn dropColumn(&self, table: &str, column: &str) -> Result<(Change, bool)> {
        ensure!(self.mode == Mode::Full, "删除列需要完全放行模式");
        let db = self.exportDb(true)?;
        let t = quote(table);
        let col = quote(column);
        let wr: bool = db
            .query_row(
                "SELECT wr FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?",
                [table],
                |r| r.get(0),
            )
            .context("只能删除普通表的列")?;
        let columns = self.columns(table)?;
        let id = columns
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(column))
            .context("找不到要删除的列")?;
        ensure!(!columns[id].pk, "不能删除主键列");
        let mut copy = columns
            .iter()
            .enumerate()
            .filter(|(i, c)| *i != id && !c.generated)
            .map(|(_, c)| quote(&c.name))
            .collect::<Vec<_>>();
        ensure!(!copy.is_empty(), "至少保留一个非生成列");

        // Ask SQLite to resolve column references in a schema-only private database.
        // A unique marker distinguishes references from strings and similar names.
        let scratch = Connection::open_in_memory()?;
        scratch.execute_batch("PRAGMA trusted_schema=OFF")?;
        scratch.execute(&ddl(db, table, "table")?, [])?;
        let indexes = db.prepare("SELECT name,sql FROM main.sqlite_schema WHERE type='index' AND tbl_name=? AND sql IS NOT NULL ORDER BY name")?
            .query_map([table], |r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (_, sql) in &indexes {
            scratch.execute(sql, [])?;
        }
        let suffix: String = scratch.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))?;
        let tmp = format!("sqlitilite_{suffix}");
        let marker = format!("removed_{suffix}");
        scratch.execute(&format!("ALTER TABLE {t} RENAME TO {tmp}"), [])?;
        let original = ddl(&scratch, &tmp, "table")?;
        scratch.execute(
            &format!("ALTER TABLE {tmp} RENAME COLUMN {col} TO {marker}"),
            [],
        )?;
        let marked = ddl(&scratch, &tmp, "table")?;
        let (replacement, mut removed) =
            replacementTable(&original, &marked, &marker, id, columns.len())?;
        let rebuild = replacement.is_some();
        checkReferences(db, table, column, rebuild)?;
        let mut parts = vec![];
        let mut restore = vec![];
        for (name, sql) in indexes {
            if ddl(&scratch, &name, "index")?.contains(&marker) {
                removed.push(sql);
                if !rebuild {
                    parts.push(raw(format!("DROP INDEX {}", quote(&name))));
                }
            } else if rebuild {
                restore.push(raw(sql));
            }
        }
        let mut op = raw(format!("ALTER TABLE {t} DROP COLUMN {col}"));
        if let Some(create) = replacement {
            ensure!(
                !self.queued,
                "此表需要重建，大库模式无法预览，请使用写入脚本"
            );
            if !wr {
                let rowid = ["rowid", "oid", "_rowid_"]
                    .into_iter()
                    .find(|n| !columns.iter().any(|c| c.name.eq_ignore_ascii_case(n)))
                    .context("无法安全保留行号")?;
                copy.insert(0, quote(rowid));
            }
            let names = copy.join(",");
            parts.push(raw(create));
            parts.push(raw(format!(
                "INSERT OR ABORT INTO {tmp} ({names}) SELECT {names} FROM {t}"
            )));
            // AUTOINCREMENT may be ahead of the largest surviving primary key.
            if tokens(&original).any(|(w, _)| w.eq_ignore_ascii_case("AUTOINCREMENT")) {
                let mut seq = raw(format!(
                    "UPDATE sqlite_sequence SET seq=max(seq,coalesce((SELECT seq FROM sqlite_sequence WHERE name=?),0)) WHERE name='{tmp}'"
                ));
                seq.args.push(Value::Text(table.to_owned()));
                parts.push(seq);
            }
            parts.push(raw(format!("DROP TABLE {t}")));
            parts.push(raw(format!("ALTER TABLE {tmp} RENAME TO {t}")));
            parts.extend(restore);
        } else if !parts.is_empty() {
            parts.push(op.clone());
        }
        op.parts = parts;
        op.title = format!("删除 {t}.{col} 及该列全部数据");
        if !removed.is_empty() {
            op.title.push_str(&format!(
                "\n同时移除以下约束或索引，可能允许原本禁止的数据：\n{}",
                removed.join("\n")
            ));
        }
        Ok((op, !removed.is_empty()))
    }
}
