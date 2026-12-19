use crate::{
    database::*,
    editing,
    session::{editText, parse},
};
use anyhow::{Context, Result, ensure};
use std::fmt::Write;

fn record(out: &mut String, fields: impl IntoIterator<Item = String>) -> Result<()> {
    for (i, field) in fields.into_iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        if field.contains([',', '\n', '\r', '"']) || field.is_empty() {
            out.push('"');
            out.push_str(&field.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(&field);
        }
        ensure!(
            out.len() <= 8 * 1024 * 1024 - 2,
            "导出内容超过 8 MiB，请缩小查询范围"
        );
    }
    out.push_str("\r\n");
    Ok(())
}

pub fn page(grid: &Grid) -> Result<Vec<u8>> {
    ensure!(!grid.columns.is_empty(), "没有可导出的列");
    let mut out = String::new();
    record(&mut out, grid.columns.iter().map(|c| c.name.clone()))?;
    for row in &grid.rows {
        ensure!(
            !row.iter().any(editing::largeBlob),
            "含有大 BLOB，请用查询排除该列后导出"
        );
        record(&mut out, row.iter().map(editText))?;
    }
    Ok(out.into_bytes())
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
