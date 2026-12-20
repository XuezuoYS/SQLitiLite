use crate::{
    database::*,
    editing,
    session::{editText, parse},
};
use anyhow::{Context, Result, ensure};
use rusqlite::{params_from_iter, types::ValueRef};
use std::{
    fmt::Write,
    io::{BufWriter, Write as IoWrite},
    path::Path,
};

fn field(out: &mut impl IoWrite, text: &str, prefix: bool) -> Result<()> {
    let tag = if prefix { b"text:".as_slice() } else { b"" };
    if (text.is_empty() && !prefix) || text.contains([',', '\n', '\r', '"']) {
        out.write_all(b"\"")?;
        out.write_all(tag)?;
        for (i, part) in text.split('"').enumerate() {
            if i > 0 {
                out.write_all(b"\"\"")?;
            }
            out.write_all(part.as_bytes())?;
        }
        out.write_all(b"\"")?;
    } else {
        out.write_all(tag)?;
        out.write_all(text.as_bytes())?;
    }
    Ok(())
}

fn cell(out: &mut impl IoWrite, value: ValueRef<'_>) -> Result<()> {
    match value {
        ValueRef::Null => out.write_all(b"NULL")?,
        ValueRef::Integer(i) => write!(out, "{i}")?,
        ValueRef::Real(x) => write!(out, "{x:?}")?,
        ValueRef::Text(bytes) => {
            let text = std::str::from_utf8(bytes).context("字段不是 UTF-8 文本")?;
            let prefix = text.is_empty()
                || text.starts_with("text:")
                || text.starts_with("hex:")
                || text == "NULL"
                || text.parse::<f64>().is_ok_and(f64::is_finite);
            field(out, text, prefix)?;
        }
        ValueRef::Blob(bytes) => {
            out.write_all(b"hex:")?;
            const HEX: &[u8] = b"0123456789abcdef";
            let mut buf = [0; 8192];
            for chunk in bytes.chunks(buf.len() / 2) {
                for (pair, b) in buf.as_chunks_mut::<2>().0.iter_mut().zip(chunk) {
                    pair[0] = HEX[(b >> 4) as usize];
                    pair[1] = HEX[(b & 15) as usize];
                }
                out.write_all(&buf[..chunk.len() * 2])?;
            }
        }
    }
    Ok(())
}

#[derive(Clone, Copy)]
pub struct Scope {
    pub filtered: bool,
    pub preview: bool,
}

pub fn stream(db: &Database, view: &View, scope: Scope, path: &Path) -> Result<usize> {
    let conn = db.exportDb(scope.preview)?;
    // A large unindexed ORDER BY may need an external merge sort.
    let spill =
        scope.filtered && !view.sort.is_empty() && (!scope.preview || db.changes.is_empty());
    if spill {
        conn.execute_batch("PRAGMA temp_store=FILE")?;
    }
    let result = editing::exportWith(path, |file| {
        let tx = conn.unchecked_transaction()?;
        ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM pragma_table_list WHERE schema='main' AND type='table' AND name=?)",[&view.table],|r|r.get::<_,bool>(0))?,"所选来源中没有该普通表");
        let mut sql = format!("SELECT * FROM main.{}", quote(&view.table));
        let mut args = vec![];
        if scope.filtered {
            let columns: Vec<_> = tx
                .prepare(&sql)?
                .column_names()
                .map(|n| Column {
                    name: n.to_string(),
                    ..Default::default()
                })
                .collect();
            let (clause, params) = view.whereClause(&columns)?;
            args = params;
            sql.push_str(&clause);
            if !view.sort.is_empty() {
                view.validateOrder(&columns)?;
                sql.push_str(" ORDER BY ");
                sql.push_str(&view.ordering());
            }
        }
        let mut stmt = tx.prepare(&sql)?;
        let count = stmt.column_count();
        let mut out = BufWriter::with_capacity(65536, file);
        for (i, name) in stmt.column_names().enumerate() {
            if i > 0 {
                out.write_all(b",")?;
            }
            field(&mut out, name, false)?;
        }
        out.write_all(b"\r\n")?;
        let mut rows = stmt.query(params_from_iter(args))?;
        let mut n = 0;
        while let Some(row) = rows.next()? {
            for i in 0..count {
                if i > 0 {
                    out.write_all(b",")?;
                }
                cell(&mut out, row.get_ref(i)?)?;
            }
            out.write_all(b"\r\n")?;
            n += 1;
        }
        out.flush()?;
        Ok(n)
    });
    if spill {
        conn.execute_batch("PRAGMA temp_store=MEMORY")?;
    }
    result
}

fn record(out: &mut Vec<u8>, fields: impl IntoIterator<Item = String>) -> Result<()> {
    for (i, value) in fields.into_iter().enumerate() {
        if i > 0 {
            out.push(b',');
        }
        field(out, &value, false)?;
        ensure!(
            out.len() <= 8 * 1024 * 1024 - 2,
            "导出内容超过 8 MiB，请缩小查询范围"
        );
    }
    out.extend_from_slice(b"\r\n");
    Ok(())
}

pub fn page(grid: &Grid) -> Result<Vec<u8>> {
    ensure!(!grid.columns.is_empty(), "没有可导出的列");
    let mut out = Vec::new();
    record(&mut out, grid.columns.iter().map(|c| c.name.clone()))?;
    for row in &grid.rows {
        ensure!(
            !row.iter().any(editing::largeBlob),
            "含有大 BLOB，请用查询排除该列后导出"
        );
        record(&mut out, row.iter().map(editText))?;
    }
    Ok(out)
}

pub fn import(table: &str, grid: &Grid, bytes: &[u8]) -> Result<Change> {
    ensure!(grid.ordinary, "请选择普通表");
    let text = std::str::from_utf8(bytes).context("请选择 UTF-8 CSV 文件")?;
    let records = editing::delimited(text.trim_start_matches('\u{feff}'), ',')?;
    ensure!(records.len() > 1, "需要表头和至少一行数据");
    let header = &records[0];
    let mut names = Vec::new();
    for name in header {
        let col = grid
            .columns
            .iter()
            .find(|c| c.name == *name && !c.generated)
            .with_context(|| format!("找不到可写列 {name}"))?;
        let quoted = quote(&col.name);
        ensure!(!names.contains(&quoted), "表头重复 {name}");
        names.push(quoted);
    }
    let sql = format!(
        "INSERT OR ABORT INTO {} ({}) VALUES ({})",
        quote(table),
        names.join(", "),
        vec!["?"; names.len()].join(",")
    );
    let mut title = format!(
        "CSV · 向 {} 新增 {} 行\n{}",
        quote(table),
        records.len() - 1,
        names.join("   |   ")
    );
    let mut parts = Vec::with_capacity(records.len() - 1);
    for (i, row) in records[1..].iter().enumerate() {
        let args = row
            .iter()
            .map(|s| parse(s))
            .collect::<Result<Vec<_>>>()
            .with_context(|| format!("第 {} 行数据", i + 1))?;
        write!(title, "\n{}    {row:?}", i + 1)?;
        parts.push(Change {
            sql: sql.clone(),
            args,
            parts: vec![],
            title: String::new(),
            affected: None,
            kind: Kind::Row,
            target: None,
        });
    }
    Ok(Change {
        sql: String::new(),
        args: vec![],
        parts,
        title,
        affected: None,
        kind: Kind::Row,
        target: None,
    })
}
