use crate::{
    database::{Column, View, quote},
    sql::{Tone, tokens},
};
use anyhow::{Context, Result, bail, ensure};
use rusqlite::types::Value;

fn column<'a>(word: &str, columns: &'a [Column]) -> Result<&'a str> {
    let name = if let Some(rest) = word.strip_prefix('"') {
        rest.strip_suffix('"')
            .context("列名缺少双引号")?
            .replace("\"\"", "\"")
    } else {
        ensure!(
            word.chars().all(|c| c.is_alphanumeric() || c == '_'),
            "请用双引号包住特殊列名"
        );
        word.to_owned()
    };
    Ok(&columns
        .iter()
        .find(|c| c.name.eq_ignore_ascii_case(&name))
        .with_context(|| format!("找不到列 {name}"))?
        .name)
}

fn words(input: &str) -> Result<impl Iterator<Item = (&str, Tone)>> {
    ensure!(
        input.len() <= 8192 && !input.contains('\0'),
        "条件或排序过长或包含空字符"
    );
    Ok(tokens(input).filter(|(w, _)| !w.trim().is_empty()))
}

pub fn sort(input: &str, columns: &[Column]) -> Result<Vec<(String, bool)>> {
    let mut list = Vec::new();
    let mut it = words(input)?.peekable();
    while let Some((word, _)) = it.next() {
        let name = column(word, columns)?;
        ensure!(
            !list.iter().any(|(n, _): &(String, bool)| n == name),
            "重复排序列 {name}"
        );
        let desc = it
            .next_if(|(w, _)| w.eq_ignore_ascii_case("DESC"))
            .is_some();
        if !desc {
            it.next_if(|(w, _)| w.eq_ignore_ascii_case("ASC"));
        }
        list.push((name.to_owned(), desc));
        if let Some((sep, _)) = it.next() {
            ensure!(
                sep == "," && it.peek().is_some(),
                "排序示例：name ASC, id DESC"
            );
        }
    }
    Ok(list)
}

// Only emit known operators, quoted column names and bound literals.
// SQLite checks expression syntax and applies its usual precedence.
fn expression(input: &str, columns: &[Column], args: &mut Vec<Value>) -> Result<String> {
    let mut out = String::new();
    let mut depth = 0;
    let mut it = words(input)?.peekable();
    while let Some((w, t)) = it.next() {
        let upper = w.to_ascii_uppercase();
        let value = match (w, t) {
            (_, Tone::String) => {
                let text = w[1..].strip_suffix('\'').context("字符串缺少结束单引号")?;
                Some(Value::Text(text.replace("''", "'")))
            }
            (_, Tone::Number) => {
                let mut number = w.to_owned();
                if it.next_if(|(w, _)| *w == ".").is_some() {
                    number.push('.');
                    number.push_str(
                        it.next()
                            .filter(|(_, t)| *t == Tone::Number)
                            .context("小数格式错误")?
                            .0,
                    );
                }
                Some(if let Ok(i) = number.parse() {
                    Value::Integer(i)
                } else {
                    let x: f64 = number.parse().context("数字格式错误")?;
                    ensure!(x.is_finite(), "数字超出范围");
                    Value::Real(x)
                })
            }
            ("(", _) => {
                depth += 1;
                out.push('(');
                None
            }
            (")", _) => {
                ensure!(depth > 0, "括号不匹配");
                depth -= 1;
                out.push(')');
                None
            }
            ("<" | ">" | "!" | "=", _) => {
                out.push_str(w);
                if let Some((next, _)) = it.next_if(|(n, _)| *n == "=" || (w == "<" && *n == ">")) {
                    out.push_str(next);
                }
                None
            }
            ("+" | "-" | ",", _) => {
                out.push_str(w);
                None
            }
            _ if matches!(
                upper.as_str(),
                "IS" | "NULL"
                    | "AND"
                    | "OR"
                    | "NOT"
                    | "LIKE"
                    | "GLOB"
                    | "IN"
                    | "BETWEEN"
                    | "ESCAPE"
                    | "TRUE"
                    | "FALSE"
            ) =>
            {
                out.push_str(&upper);
                None
            }
            (_, Tone::Comment) => bail!("筛选条件不支持注释"),
            _ => {
                ensure!(
                    !matches!(it.peek(), Some(("(", _))),
                    "不支持函数，请用 F6 查询"
                );
                out.push_str(&quote(column(w, columns)?));
                None
            }
        };
        if let Some(value) = value {
            args.push(value);
            out.push('?');
        }
        out.push(' ');
    }
    ensure!(depth == 0 && !out.is_empty(), "请检查筛选括号和内容");
    Ok(out)
}

impl View {
    pub fn whereClause(&self, columns: &[Column]) -> Result<(String, Vec<Value>)> {
        let mut args = Vec::new();
        let mut parts = Vec::new();
        if !self.filter.is_empty() {
            let search=columns.iter().map(|c|format!("CASE WHEN typeof({0})!='blob' THEN instr(lower(CAST({0} AS TEXT)),lower(?1))>0 ELSE 0 END",quote(&c.name))).collect::<Vec<_>>().join(" OR ");
            parts.push(format!("({search})"));
            args.push(Value::Text(self.filter.clone()));
        }
        if !self.condition.is_empty() {
            parts.push(format!(
                "({})",
                expression(&self.condition, columns, &mut args)?
            ));
        }
        let clause = if parts.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", parts.join(" AND "))
        };
        Ok((clause, args))
    }
    pub fn validateOrder(&self, columns: &[Column]) -> Result<()> {
        for (name, _) in &self.sort {
            ensure!(
                columns.iter().any(|c| c.name == *name),
                "排序列已不存在，请重新筛选"
            );
        }
        Ok(())
    }
    pub fn ordering(&self) -> String {
        self.sort
            .iter()
            .map(|(n, d)| format!("{} {}", quote(n), if *d { "DESC" } else { "ASC" }))
            .collect::<Vec<_>>()
            .join(", ")
    }
    pub fn marker(&self, name: &str) -> String {
        self.sort
            .iter()
            .enumerate()
            .find(|(_, (n, _))| n == name)
            .map_or_else(String::new, |(i, (_, d))| {
                format!(" {}{}", if *d { "↓" } else { "↑" }, i + 1)
            })
    }
    pub fn summary(&self) -> String {
        [&self.filter, &self.condition]
            .into_iter()
            .filter(|s| !s.is_empty())
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" · ")
    }
}
