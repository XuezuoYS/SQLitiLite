use crate::database::quote;
use anyhow::{Context, Result, ensure};
use rusqlite::Connection;
use std::collections::BTreeMap;

type Definitions = BTreeMap<(String, String), Option<String>>;

#[derive(PartialEq)]
struct Column {
    name: String,
    declared: String,
    required: bool,
    default: Option<String>,
    key: i64,
    hidden: i64,
}

fn columns(db: &Connection, table: &str) -> Result<Vec<Column>> {
    let mut stmt = db.prepare(&format!("PRAGMA main.table_xinfo({})", quote(table)))?;
    Ok(stmt
        .query_map([], |r| {
            Ok(Column {
                name: r.get(1)?,
                declared: r.get(2)?,
                required: r.get(3)?,
                default: r.get(4)?,
                key: r.get(5)?,
                hidden: r.get(6)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?)
}

fn definitions(db: &Connection) -> Result<Definitions> {
    let mut stmt = db.prepare("SELECT type,name,sql FROM main.sqlite_schema")?;
    Ok(stmt
        .query_map([], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?)
}

// Compile all trigger events, including those on other tables that write into
// the altered table. Never step the statements or run trigger bodies.
fn validateTriggers(db: &Connection) -> Result<()> {
    let mut stmt = db.prepare(
        "SELECT DISTINCT t.tbl_name, o.type='view'
        FROM main.sqlite_schema t JOIN main.sqlite_schema o
        ON o.name=t.tbl_name AND o.type IN ('view','table') WHERE t.type='trigger'",
    )?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(0)?;
        let view: bool = row.get(1)?;
        let table = quote(&name);
        let fields = columns(db, &name)?
            .into_iter()
            .filter(|c| c.hidden == 0)
            .map(|c| format!("{}=NULL", quote(&c.name)))
            .collect::<Vec<_>>()
            .join(",");
        for sql in [
            format!("INSERT INTO main.{table} DEFAULT VALUES"),
            format!("UPDATE main.{table} SET {fields}"),
            format!("DELETE FROM main.{table}"),
        ] {
            if let Err(e) = db.prepare(&format!("EXPLAIN {sql}")) {
                // A view may have an INSTEAD OF trigger for only one event.
                if view
                    && e.to_string()
                        .starts_with(&format!("cannot modify {name} because it is a view"))
                {
                    continue;
                }
                return Err(e).with_context(|| format!("无法验证 {name} 上的触发器"));
            }
        }
    }
    Ok(())
}

pub struct Schema {
    definitions: Definitions,
    views: BTreeMap<String, Vec<Column>>,
    target: Option<(String, Vec<Column>)>,
}
impl Schema {
    pub fn capture(db: &Connection, target: Option<&str>) -> Result<Self> {
        let definitions = definitions(db)?;
        let mut views = BTreeMap::new();
        for (kind, name) in definitions.keys() {
            if kind == "view" {
                db.prepare(&format!("SELECT * FROM main.{} LIMIT 0", quote(name)))
                    .with_context(|| format!("视图 {name} 无法使用"))?;
                views.insert(name.clone(), columns(db, name)?);
            }
        }
        validateTriggers(db)?;
        let target = match target {
            Some(name) => Some((name.to_owned(), columns(db, name)?)),
            None => None,
        };
        Ok(Self {
            definitions,
            views,
            target,
        })
    }
    pub fn verify(self, db: &Connection) -> Result<()> {
        let after = Self::capture(db, None)?;
        for (key, sql) in self.definitions {
            if key.0 == "table"
                && self
                    .target
                    .as_ref()
                    .is_some_and(|(table, _)| key.1 == *table)
            {
                continue;
            }
            ensure!(
                after.definitions.get(&key) == Some(&sql),
                "已有对象 {} 的定义发生变化",
                key.1
            );
        }
        for (name, fields) in self.views {
            ensure!(
                after.views.get(&name) == Some(&fields),
                "视图 {name} 的输出列发生变化"
            );
        }
        if let Some((table, original)) = self.target {
            let mut fields = columns(db, &table)?;
            let added = fields.pop().context("追加列失败")?;
            ensure!(
                fields == original
                    && !added.required
                    && added.default.is_none()
                    && added.key == 0
                    && added.hidden == 0,
                "表 {table} 的原有列发生变化或新增列不安全"
            );
        }
        Ok(())
    }
}

pub fn identifiers(db: &Connection) -> Result<(i64, i64)> {
    Ok((
        db.query_row("PRAGMA main.user_version", [], |r| r.get(0))?,
        db.query_row("PRAGMA main.application_id", [], |r| r.get(0))?,
    ))
}

pub fn foreignKeys(db: &Connection) -> Result<()> {
    let mut stmt = db.prepare("PRAGMA main.foreign_key_check")?;
    let mut rows = stmt.query([])?;
    if let Some(r) = rows.next()? {
        let child: String = r.get(0)?;
        let parent: String = r.get(2)?;
        anyhow::bail!("外键检查未通过，表 {child} 引用的 {parent} 记录不存在");
    }
    Ok(())
}
