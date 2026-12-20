use super::*;

pub(super) struct SavedCell {
    row: usize,
    col: usize,
    keys: Vec<(String, Value)>,
    schema: bool,
}

impl Session {
    pub fn rememberQueryStart(&mut self) {
        if self.queryStart.is_some() || !self.view.query.is_empty() {
            return;
        }
        let Some(keys) = self.grid.keys.get(self.row) else {
            return;
        };
        self.queryStart = Some(SavedCell {
            row: self.view.offset() + self.row,
            col: self.col,
            schema: self.view.schema,
            keys: self
                .grid
                .keyNames
                .iter()
                .cloned()
                .zip(keys.iter().cloned())
                .collect(),
        });
    }

    fn queryTarget(&self) -> Result<Option<(String, usize, usize)>> {
        // A compound SELECT can report the first branch's origin for every row.
        if crate::sql::tokens(&self.view.query)
            .any(|(token, _)| token.eq_ignore_ascii_case("UNION"))
        {
            return Ok(None);
        }
        let Some(row) = self.grid.rows.get(self.row) else {
            return Ok(None);
        };
        let Some((table, name)) = self
            .grid
            .columns
            .get(self.col)
            .and_then(|c| c.origin.as_ref())
        else {
            return Ok(None);
        };
        let db = self.db.as_ref().context("请先打开数据库")?;
        let columns = db.columns(table)?;
        let Some(col) = columns.iter().position(|c| c.name == *name) else {
            return Ok(None);
        };
        // Match source names, not aliases. Exclude expressions, BLOB previews
        // and values supplied by other tables in a join.
        let fields: Vec<_> = self
            .grid
            .columns
            .iter()
            .zip(row)
            .filter_map(|(c, value)| {
                let (source, field) = c.origin.as_ref()?;
                (source == table && !crate::editing::largeBlob(value))
                    .then_some((field.as_str(), value))
            })
            .collect();
        Ok(db
            .locateRow(table, &columns, &fields)?
            .map(|pos| (table.clone(), pos, col)))
    }

    fn previousCell(&self) -> Result<Option<(String, usize, usize)>> {
        let Some(saved) = &self.queryStart else {
            return Ok(None);
        };
        let table = &self.view.table;
        let row = if saved.keys.is_empty() {
            saved.row
        } else {
            let db = self.db.as_ref().context("请先打开数据库")?;
            let keys: Vec<_> = saved
                .keys
                .iter()
                .map(|(name, v)| (name.as_str(), v))
                .collect();
            let Some(row) = db.locateRow(table, &db.columns(table)?, &keys)? else {
                return Ok(None);
            };
            row
        };
        Ok(Some((table.clone(), row, saved.col)))
    }

    pub fn closeQuery(&mut self) -> Result<()> {
        let ran = !self.view.query.is_empty();
        let target = if ran { self.queryTarget()? } else { None };
        let missed = ran && target.is_none();
        let schema = missed && self.queryStart.as_ref().is_some_and(|cell| cell.schema);
        let target = match target {
            Some(cell) => Some(cell),
            None => self.previousCell()?,
        };
        let restored = target.is_some();
        let (table, row, col) = target.unwrap_or_else(|| (self.view.table.clone(), 0, 0));
        let size = self.view.size();
        self.load(View {
            table,
            schema,
            page: row / size,
            pageSize: self.view.pageSize,
            ..Default::default()
        })?;
        self.row = (row % size).min(self.grid.rows.len().saturating_sub(1));
        self.col = col.min(self.grid.columns.len().saturating_sub(1));
        self.cancel();
        if missed {
            self.message = if restored {
                "无法定位，已返回查询前选中的单元格"
            } else {
                "无法定位到原表单元格，已恢复默认视图"
            }
            .into();
        }
        Ok(())
    }
}
