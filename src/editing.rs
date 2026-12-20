use crate::{
    database::*,
    session::{Session, editText, parse},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::types::Value;
use std::{
    fmt::Write as _,
    io::{Read, Write},
    path::Path,
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_CELLS: usize = 4096;
fn describe(v: &Value) -> String {
    match v {
        Value::Blob(b) => format!("BLOB · {} B · BLAKE3 {}", b.len(), blake3::hash(b)),
        _ => format!("{v:?}"),
    }
}
pub fn readFile(path: &Path) -> Result<Vec<u8>> {
    ensure!(path.is_file(), "请选择普通文件");
    let mut bytes = vec![];
    std::fs::File::open(path)?
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= MAX_BYTES, "单次导入上限为 8 MiB");
    Ok(bytes)
}
pub fn export(path: &Path, bytes: &[u8]) -> Result<()> {
    exportWith(path, |out| {
        out.write_all(bytes)?;
        Ok(())
    })
}
pub fn exportWith<T>(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<T>,
) -> Result<T> {
    ensure!(crate::backup::newTarget(path)? == path, "目标目录已变化");
    let mut tmp = tempfile::NamedTempFile::new_in(path.parent().context("无效路径")?)?;
    let result = write(tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .context("无法导出，不会覆盖已有文件")?;
    Ok(result)
}
pub fn dump(bytes: &[u8], offset: usize, stride: usize, lines: usize) -> String {
    let mut s = format!(
        "{} B    第 {} / {} 页\n",
        bytes.len(),
        offset + 1,
        bytes.len().div_ceil(stride * lines).max(1)
    );
    for (i, chunk) in bytes[(offset * stride * lines).min(bytes.len())..]
        .chunks(stride)
        .take(lines)
        .enumerate()
    {
        let _ = write!(s, "{:08X}   ", offset * stride * lines + i * stride);
        for b in chunk {
            let _ = write!(s, "{b:02X} ");
        }
        if stride == 8 {
            s.push_str(&"   ".repeat(8 - chunk.len()));
            s.push_str("  ");
            for b in chunk {
                s.push(if b.is_ascii_graphic() {
                    *b as char
                } else {
                    '.'
                });
            }
        }
        s.push('\n');
    }
    s
}
pub fn largeBlob(v: &Value) -> bool {
    isPlaceholder(v) || matches!(v,Value::Blob(b) if b.len()>65536)
}
fn isPlaceholder(v: &Value) -> bool {
    matches!(v,Value::Text(s) if s.starts_with("[BLOB · ") && s.ends_with("· 仅预览]"))
}

impl Session {
    pub fn extendSelection(&mut self, shift: bool) {
        if shift {
            self.anchor.get_or_insert((self.row, self.col));
        } else {
            self.anchor = None;
        }
    }
    pub fn bounds(&self) -> (usize, usize, usize, usize) {
        let (r, c) = self.anchor.unwrap_or((self.row, self.col));
        (
            r.min(self.row),
            c.min(self.col),
            r.max(self.row),
            c.max(self.col),
        )
    }
    pub fn selected(&self, r: usize, c: usize) -> bool {
        let (top, left, bottom, right) = self.bounds();
        (top..=bottom).contains(&r) && (left..=right).contains(&c)
    }
    pub fn selectionLabel(&self) -> String {
        let (a, b, c, d) = self.bounds();
        format!("{} 行 × {} 列", c - a + 1, d - b + 1)
    }
    pub fn copyCells(&mut self) -> Result<()> {
        let (a, b, c, d) = self.bounds();
        ensure!(
            c < self.grid.rows.len() && d < self.grid.columns.len(),
            "请选择单元格"
        );
        let mut text = String::new();
        for row in &self.grid.rows[a..=c] {
            if !text.is_empty() {
                text.push('\n');
            }
            for (idx, v) in row[b..=d].iter().enumerate() {
                ensure!(!largeBlob(v), "大字段请通过 Ctrl+G 导出");
                if idx > 0 {
                    text.push('\t');
                }
                let t = editText(v);
                if t.contains(['\t', '\r', '\n', '"']) {
                    text.push('"');
                    text.push_str(&t.replace('"', "\"\""));
                    text.push('"');
                } else {
                    text.push_str(&t);
                }
                ensure!(text.len() <= MAX_BYTES, "复制内容超过 8 MiB");
            }
        }
        self.clipboard = text;
        self.message = format!("已复制 {}", self.selectionLabel());
        Ok(())
    }
    pub fn blobBytes(&self) -> Result<Vec<u8>> {
        let value = self
            .grid
            .rows
            .get(self.row)
            .and_then(|r| r.get(self.col))
            .context("请选择单元格")?;
        match value {
            Value::Blob(bytes) => Ok(bytes.clone()),
            _ if isPlaceholder(value) && self.grid.ordinary && !self.grid.keyNames.is_empty() => {
                self.db.as_ref().context("请先打开数据库")?.readBlob(
                    &self.view.table,
                    &self.grid.columns[self.col].name,
                    &self.grid.keyNames,
                    &self.grid.keys[self.row],
                )
            }
            _ => bail!("当前单元格不是可读取的 BLOB"),
        }
    }
    pub fn cellChange(
        &self,
        row: usize,
        col: usize,
        value: Value,
        batch: bool,
    ) -> Result<Option<Change>> {
        ensure!(
            self.mode() != Mode::Read && self.grid.ordinary && !self.grid.keyNames.is_empty(),
            "请在编辑模式选择可唯一定位的普通表"
        );
        let column = self.grid.columns.get(col).context("超出列范围")?;
        ensure!(
            !column.generated && (!column.pk || (!batch && self.mode() == Mode::Full)),
            "不能修改受保护的列 {}",
            column.name
        );
        let old = &self.grid.rows.get(row).context("超出当前页")?[col];
        if *old == value {
            return Ok(None);
        }
        ensure!(!batch || !largeBlob(old), "批量操作不支持仅预览的大字段");
        let keys = &self.grid.keys[row];
        let whereClause = self
            .grid
            .keyNames
            .iter()
            .map(|k| format!("{} IS ?", quote(k)))
            .collect::<Vec<_>>()
            .join(" AND ");
        let sql = format!(
            "UPDATE OR ABORT {} SET {}=? WHERE {whereClause}",
            quote(&self.view.table),
            quote(&column.name)
        );
        let title = format!(
            "修改 {}.{} · {}  {} → {}",
            quote(&self.view.table),
            quote(&column.name),
            self.keyLabelAt(row),
            describe(old),
            describe(&value)
        );
        let mut args = vec![value];
        args.extend_from_slice(keys);
        Ok(Some(Change {
            parts: vec![],
            args,
            sql,
            title,
            kind: Kind::Row,
            affected: None,
            target: Some(RowTarget {
                table: self.view.table.clone(),
                keys: keys.clone(),
                column: Some(col),
            }),
        }))
    }
    pub fn matrixChange(&self, input: &str, fill: bool) -> Result<Change> {
        let (a, b, c, d) = self.bounds();
        let data = if fill {
            vec![vec![input.to_owned()]]
        } else {
            delimited(input, '\t')?
        };
        let (rows, cols) = if fill {
            (c - a + 1, d - b + 1)
        } else {
            (data.len(), data[0].len())
        };
        ensure!(
            a + rows <= self.grid.rows.len() && b + cols <= self.grid.columns.len(),
            "粘贴范围超出当前页"
        );
        ensure!(
            fill || (a == c && b == d) || (rows == c - a + 1 && cols == d - b + 1),
            "粘贴数据与选区大小不同"
        );
        ensure!(
            rows * cols <= MAX_CELLS
                && (!fill || input.len().saturating_mul(rows * cols) <= MAX_BYTES),
            "批量编辑超出限制"
        );
        let mut parts = vec![];
        let mut title = format!(
            "{} · {rows} 行 × {cols} 列",
            if fill { "填充" } else { "粘贴" }
        );
        for (r, row) in data.iter().cycle().take(rows).enumerate() {
            for (col, field) in row.iter().cycle().take(cols).enumerate() {
                let v = parse(field)?;
                if let Some(change) = self.cellChange(a + r, b + col, v, true)? {
                    title.push('\n');
                    title.push_str(&change.title);
                    parts.push(change);
                }
            }
        }
        ensure!(!parts.is_empty(), "值没有变化");
        Ok(Change {
            parts,
            sql: String::new(),
            args: vec![],
            title,
            kind: Kind::Row,
            affected: None,
            target: None,
        })
    }
}

pub fn delimited(s: &str, separator: char) -> Result<Vec<Vec<String>>> {
    ensure!(
        !s.is_empty() && s.len() <= MAX_BYTES,
        "内容为空或超过 8 MiB"
    );
    let mut rows = vec![];
    let mut row = vec![];
    let mut chars = s.chars().peekable();
    let mut count = 0;
    loop {
        let mut value = String::new();
        if chars.peek() == Some(&'"') {
            chars.next();
            loop {
                match chars.next() {
                    Some('"') if chars.peek() == Some(&'"') => {
                        chars.next();
                        value.push('"');
                    }
                    Some('"') => break,
                    Some(ch) => value.push(ch),
                    None => bail!("引号未闭合"),
                }
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch == separator || matches!(ch, '\r' | '\n') {
                    break;
                }
                value.push(ch);
                chars.next();
            }
        }
        count += 1;
        ensure!(count <= MAX_CELLS, "一次最多读取 4096 个单元格");
        row.push(value);
        match chars.next() {
            Some(ch) if ch == separator => continue,
            Some('\r') => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
            }
            Some('\n') | None => {}
            _ => bail!("引号后应为分隔符或换行"),
        }
        rows.push(std::mem::take(&mut row));
        if chars.peek().is_none() {
            break;
        }
    }
    ensure!(
        rows.iter().all(|r| r.len() == rows[0].len()),
        "各行列数不同"
    );
    Ok(rows)
}
