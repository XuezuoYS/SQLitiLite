use anyhow::{Context, Result, ensure};
use rusqlite::{Batch, Connection, fallible_iterator::FallibleIterator};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Tone {
    Plain,
    Keyword,
    String,
    Number,
    Comment,
    Name,
}

// Highlighting only. SQLite parses and authorizes every statement itself.
pub fn tokens(mut input: &str) -> impl Iterator<Item = (&str, Tone)> {
    std::iter::from_fn(move || {
        let first = input.chars().next()?;
        if input.len() > 256 * 1024 {
            return Some((std::mem::take(&mut input), Tone::Plain));
        }
        let (length, tone) = if input.starts_with("--") {
            (input.find('\n').unwrap_or(input.len()), Tone::Comment)
        } else if let Some(block) = input.strip_prefix("/*") {
            (
                block.find("*/").map_or(input.len(), |i| i + 4),
                Tone::Comment,
            )
        } else if matches!(first, '\'' | '"' | '[' | '\u{60}') {
            let end = if first == '[' { ']' } else { first };
            let mut i = 1;
            while let Some(pos) = input[i..].find(end) {
                i += pos + 1;
                if first != '[' && input[i..].starts_with(end) {
                    i += 1;
                } else {
                    break;
                }
            }
            if !input[..i].ends_with(end) || i == 1 {
                i = input.len();
            }
            (
                i,
                if first == '\'' {
                    Tone::String
                } else {
                    Tone::Name
                },
            )
        } else if first.is_alphanumeric() || first == '_' {
            let n = input
                .find(|c: char| !c.is_alphanumeric() && c != '_')
                .unwrap_or(input.len());
            let kind = if first.is_ascii_digit() {
                Tone::Number
            } else if matches!(
                input[..n].to_ascii_uppercase().as_str(),
                "SELECT"
                    | "DISTINCT"
                    | "FROM"
                    | "WHERE"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "NULL"
                    | "IS"
                    | "LIKE"
                    | "BETWEEN"
                    | "IN"
                    | "ORDER"
                    | "GROUP"
                    | "BY"
                    | "ASC"
                    | "DESC"
                    | "LIMIT"
                    | "OFFSET"
                    | "HAVING"
                    | "AS"
                    | "UNION"
                    | "ALL"
                    | "EXCEPT"
                    | "JOIN"
                    | "INNER"
                    | "LEFT"
                    | "OUTER"
                    | "ON"
                    | "WITH"
                    | "RECURSIVE"
                    | "INSERT"
                    | "INTO"
                    | "VALUES"
                    | "DELETE"
                    | "UPDATE"
                    | "SET"
                    | "CREATE"
                    | "TABLE"
                    | "ALTER"
                    | "ADD"
                    | "COLUMN"
                    | "DROP"
                    | "VIEW"
                    | "TRIGGER"
                    | "INDEX"
                    | "UNIQUE"
                    | "PRIMARY"
                    | "KEY"
                    | "CASE"
                    | "WHEN"
                    | "THEN"
                    | "ELSE"
                    | "END"
                    | "COUNT"
                    | "MAX"
                    | "MIN"
                    | "SUM"
                    | "AVG"
                    | "BEGIN"
                    | "EXPLAIN"
                    | "QUERY"
                    | "PLAN"
                    | "PRAGMA"
                    | "TEXT"
                    | "INTEGER"
                    | "REAL"
                    | "BLOB"
            ) {
                Tone::Keyword
            } else {
                Tone::Plain
            };
            (n, kind)
        } else {
            (first.len_utf8(), Tone::Plain)
        };
        let (part, rest) = input.split_at(length);
        input = rest;
        Some((part, tone))
    })
}
pub fn indent(before: &str) -> String {
    let line = before.rsplit('\n').next().unwrap_or("");
    let mut spaces: String = line
        .chars()
        .take_while(|c| matches!(c, ' ' | '\t'))
        .collect();
    if line.trim_end().ends_with('(')
        || matches!(
            line.trim().to_ascii_uppercase().as_str(),
            "SELECT" | "SET" | "BEGIN" | "WHERE" | "WITH" | "VALUES"
        )
    {
        spaces.push_str("    ");
    }
    spaces
}
pub fn location(error: &anyhow::Error, input: &str) -> Option<(usize, usize)> {
    let rusqlite::Error::SqlInputError { sql, offset, .. } = error.downcast_ref()? else {
        return None;
    };
    let pos = usize::try_from(*offset).ok()?;
    let index = if let Some(base) = input.strip_suffix(sql.as_str()) {
        base.len().checked_add(pos)?
    } else {
        pos.checked_sub(sql.strip_suffix(input)?.len())?
    };
    let prefix = input.get(..index)?;
    Some((
        prefix.bytes().filter(|b| *b == b'\n').count() + 1,
        prefix.rsplit('\n').next()?.chars().count() + 1,
    ))
}

pub fn script(db: &Connection, input: &str, execute: bool) -> Result<()> {
    ensure!(!input.contains('\0'), "脚本不能含有空字符");
    let mut batch = Batch::new(db, input);
    let mut count = 0;
    while let Some(mut stmt) = batch
        .next()
        .with_context(|| format!("第 {} 条语句", count + 1))?
    {
        count += 1;
        ensure!(
            !stmt.readonly() && stmt.column_count() == 0 && stmt.parameter_count() == 0,
            "第 {count} 条语句须为无参数、不返回结果的写入"
        );
        if execute {
            stmt.execute([])
                .with_context(|| format!("第 {count} 条语句执行失败"))?;
        }
    }
    ensure!(count > 0, "脚本为空");
    Ok(())
}

pub fn suggestions(
    before: &str,
    objects: &[crate::database::Object],
    columns: &[crate::database::Column],
) -> (usize, Vec<String>) {
    if before.is_empty() || before.len() > 256 * 1024 {
        return (0, vec![]);
    }
    let prefix = before
        .rsplit(|c: char| !c.is_alphanumeric() && c != '_')
        .next()
        .unwrap_or_default();
    if prefix.is_empty()
        || tokens(before).last().is_some_and(|(_, t)| {
            matches!(t, Tone::String | Tone::Comment | Tone::Name | Tone::Number)
        })
    {
        return (0, vec![]);
    }
    let mut list = vec![];
    let matches = |name: &str| {
        name.get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    };
    for name in columns
        .iter()
        .map(|c| c.name.as_str())
        .chain(objects.iter().map(|o| o.name.as_str()))
        .filter(|n| matches(n))
        .take(3)
    {
        list.push(crate::database::quote(name));
    }
    for keyword in [
        "SELECT",
        "FROM",
        "WHERE",
        "ORDER BY",
        "GROUP BY",
        "LIMIT",
        "OFFSET",
        "INSERT INTO",
        "UPDATE",
        "DELETE FROM",
        "JOIN",
        "LEFT JOIN",
        "DISTINCT",
        "VALUES",
        "CREATE TABLE",
        "CREATE INDEX",
        "ALTER TABLE",
        "COUNT",
        "HAVING",
        "RETURNING",
        "WITH",
        "UNION ALL",
        "BETWEEN",
        "LIKE",
        "IS NULL",
        "AND",
        "SET",
        "DESC",
        "ASC",
    ] {
        if list.len() < 3 && matches(keyword) && keyword != prefix {
            list.push(keyword.into());
        }
    }
    (prefix.len(), list)
}
