use anyhow::{Context, Result, ensure};
use rusqlite::{
    Connection, OpenFlags,
    backup::{Backup, StepResult},
};
use std::{
    fs::{self, File},
    io::Write,
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub fn copyDb(from: &Connection, to: &mut Connection) -> Result<()> {
    let copy = Backup::new(from, to)?;
    ensure!(
        matches!(copy.step(-1)?, StepResult::Done),
        "数据库忙，无法完成快照"
    );
    Ok(())
}
fn suffix(path: &Path, end: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(end);
    name.into()
}
pub fn destination(path: &Path, count: usize, slot: usize) -> PathBuf {
    suffix(
        path,
        &if count == 1 {
            ".bak".into()
        } else {
            format!(".bak{slot}")
        },
    )
}
fn digest(path: &Path) -> Result<String> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "备份路径不是普通文件"
    );
    Ok(blake3::Hasher::new()
        .update_reader(File::open(path)?)?
        .finalize()
        .to_string())
}
fn vacant(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(e) => Err(e.into()),
        Ok(_) => Ok(false),
    }
}
pub fn newTarget(path: &Path) -> Result<PathBuf> {
    let name = path.file_name().context("请填写新文件名")?;
    let lower = name.to_string_lossy().to_ascii_lowercase();
    ensure!(
        !["-wal", "-journal", "-shm", ".sbl-pending", ".sbl-backups"]
            .iter()
            .any(|s| lower.ends_with(s))
            && !lower
                .rsplit_once(".bak")
                .is_some_and(|(_, tail)| tail.bytes().all(|n| n.is_ascii_digit())),
        "请避开 SQLite 日志和备份文件名"
    );
    ensure!(
        path.to_string_lossy()
            .rsplit(std::path::is_separator)
            .next()
            .is_some_and(|n| !matches!(n, "" | "." | "..")),
        "请填写完整文件名"
    );
    #[cfg(windows)]
    {
        let name = name.to_string_lossy();
        let stem = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !name.contains([':', '<', '>', '"', '|', '?', '*'])
                && !name.ends_with([' ', '.'])
                && !matches!(stem.as_str(), "CON" | "NUL" | "AUX" | "PRN")
                && !(stem.len() == 4
                    && stem.ends_with(|c: char| c.is_ascii_digit())
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))),
            "请使用有效的 Windows 文件名"
        );
    }
    let parent = path.parent().context("无效路径")?;
    let dir = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let dir = dir.canonicalize().context("请选择已有的目录")?;
    ensure!(dir.is_dir(), "父路径不是目录");
    let target = dir.join(name);
    ensure!(vacant(&target)?, "文件已存在，请选择其他名称");
    for ext in ["-wal", "-shm", "-journal", ".sbl-backups", ".sbl-pending"] {
        ensure!(
            vacant(&suffix(&target, ext))?,
            "发现同名数据库的日志或备份 {ext}，请换一个名称"
        );
    }
    for i in 0..=9 {
        ensure!(
            vacant(&destination(&target, if i == 0 { 1 } else { 9 }, i))?,
            "发现同名备份，请换一个名称"
        );
    }
    Ok(target)
}

pub fn createEmpty(path: &Path) -> Result<()> {
    ensure!(newTarget(path)? == path, "目标目录已变化");
    let tmp = NamedTempFile::new_in(path.parent().context("无效路径")?)?;
    {
        let db = Connection::open_with_flags(tmp.path(), OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        // Initialize the SQLite header without creating application objects.
        db.execute_batch("PRAGMA user_version = 0")?;
        verify(&db)?;
    }
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path)
        .context("无法创建文件，不会覆盖已有文件")?;
    Ok(())
}
#[derive(Default)]
pub struct Inventory {
    pub count: Option<usize>,
    pub slots: Vec<(PathBuf, String)>,
}
pub fn inventory(path: &Path) -> Result<Inventory> {
    ensure!(
        vacant(&suffix(path, ".sbl-pending"))?,
        "备份轮换尚未完成，请保留原库、备份、清单和 .sbl-pending，核对后再操作"
    );
    let manifest = suffix(path, ".sbl-backups");
    let mut result = Inventory::default();
    if !vacant(&manifest)? {
        ensure!(fs::symlink_metadata(&manifest)?.is_file(), "备份记录异常");
        ensure!(manifest.metadata()?.len() <= 1024, "备份记录过长");
        let raw = fs::read_to_string(&manifest)?;
        let mut lines = raw.lines();
        ensure!(lines.next() == Some("sblitilite v1"), "备份记录冲突");
        let hashes: Vec<_> = lines.collect();
        ensure!((1..=9).contains(&hashes.len()), "备份记录损坏");
        result.count = Some(hashes.len());
        for (i, hash) in hashes.iter().enumerate() {
            if *hash == "-" {
                continue;
            }
            ensure!(result.slots.len() == i, "备份记录不连续");
            let p = destination(path, hashes.len(), i + 1);
            ensure!(
                hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()),
                "备份校验记录损坏"
            );
            result.slots.push((p, hash.to_string()));
        }
        ensure!(!result.slots.is_empty(), "备份记录为空");
    }
    Ok(result)
}

// Directory entries need their own flush on Unix. The files are synced on both platforms.
fn syncDirectory(_dir: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(_dir)?.sync_all()?;
    Ok(())
}

// Keep the source name until the caller has checked the new entry. Never replace
// a file that appeared after the initial collision check.
fn publish(source: &Path, target: &Path, hash: &str) -> Result<()> {
    if fs::hard_link(source, target).is_err() {
        ensure!(vacant(target)?, "备份目标已被占用 {}", target.display());
        let mut out = NamedTempFile::new_in(target.parent().context("无效的备份路径")?)?;
        std::io::copy(&mut File::open(source)?, out.as_file_mut())?;
        out.as_file().sync_all()?;
        ensure!(digest(out.path())? == hash, "复制备份后校验失败");
        out.persist_noclobber(target)?.sync_all()?;
    }
    Ok(())
}

pub fn create(db: &Connection, path: &Path, count: usize) -> Result<()> {
    ensure!((1..=9).contains(&count), "备份代数应为 1 到 9");
    let dir = path.parent().context("无法定位数据库目录")?;
    let manifest = suffix(path, ".sbl-backups");
    let inventory = inventory(path)?;
    let old = inventory.slots;
    for (p, hash) in &old {
        ensure!(
            digest(p)? == *hash,
            "备份已被外部修改，停止轮换 {}",
            p.display()
        );
    }
    let slots: Vec<_> = (1..=count).map(|i| destination(path, count, i)).collect();
    for p in slots.iter().chain(old.iter().map(|e| &e.0)) {
        ensure!(
            vacant(p)? || old.iter().any(|e| e.0 == *p),
            "已有同名文件，未覆盖 {}",
            p.display()
        );
        for ext in ["-wal", "-shm", "-journal"] {
            ensure!(vacant(&suffix(p, ext))?, "备份有活动日志，请先关闭它");
        }
    }
    let tmp = NamedTempFile::new_in(dir)?;
    {
        let mut out = Connection::open(tmp.path())?;
        copyDb(db, &mut out)?;
        out.execute_batch("PRAGMA journal_mode=DELETE;")?;
    }
    let check = Connection::open_with_flags(tmp.path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    verify(&check).context("备份校验失败")?;
    drop(check);
    tmp.as_file().sync_all()?;
    let hash = digest(tmp.path())?;
    if old.first().is_some_and(|e| e.1 == hash && e.0 == slots[0]) && inventory.count == Some(count)
    {
        return syncDirectory(dir);
    }
    let mut record = NamedTempFile::new_in(dir)?;
    writeln!(record, "sblitilite v1\n{hash}")?;
    for i in 0..count - 1 {
        writeln!(record, "{}", old.get(i).map_or("-", |e| e.1.as_str()))?
    }
    record.as_file().sync_all()?;
    // Keep the incoming snapshot and previous generation until all names are in place.
    let pending = suffix(path, ".sbl-pending");
    let staged = tmp
        .persist_noclobber(&pending)
        .context("存在未完成的备份，请先检查 .sbl-pending")?;
    staged.sync_all()?;
    drop(staged);
    syncDirectory(dir)?;
    #[cfg(test)]
    crate::tests::saveCheckpoint("snapshot")?;
    let mut retired = Vec::new();
    for (i, (p, priorHash)) in old.iter().enumerate().rev() {
        if i + 1 < count {
            publish(p, &slots[i + 1], priorHash)?;
            fs::remove_file(p)?;
        } else {
            let hold = tempfile::Builder::new()
                .prefix("sbl-retired-")
                .tempfile_in(dir)?
                .into_temp_path();
            fs::rename(p, &hold)?;
            retired.push(hold.keep()?);
        }
    }
    publish(&pending, &slots[0], &hash)?;
    #[cfg(test)]
    crate::tests::saveCheckpoint("rotation")?;
    if inventory.count.is_some() {
        record.persist(&manifest)?.sync_all()?;
    } else {
        record.persist_noclobber(&manifest)?.sync_all()?;
    }
    syncDirectory(dir)?;
    ensure!(digest(&slots[0])? == hash, "最终备份校验不符，已停止保存");
    for p in retired {
        fs::remove_file(p)?
    }
    fs::remove_file(&pending)?;
    syncDirectory(dir)?;
    Ok(())
}

#[derive(Clone)]
pub struct Restore {
    pub path: PathBuf,
    pub hash: String,
}

pub fn verify(db: &Connection) -> Result<()> {
    let result: String = db.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    ensure!(result == "ok", "数据库校验失败 {result}");
    Ok(())
}

/// Copy before rotation so even the oldest generation survives a failed restore.
pub fn restore(writer: &mut Connection, target: &Path, plan: &Restore, count: usize) -> Result<()> {
    ensure!(
        inventory(target)?
            .slots
            .contains(&(plan.path.clone(), plan.hash.clone())),
        "备份记录已变化，请重新选择"
    );
    let mut tmp = tempfile::Builder::new()
        .prefix("sbl-restore-")
        .tempfile_in(target.parent().context("目录无效")?)?;
    std::io::copy(&mut File::open(&plan.path)?, tmp.as_file_mut())?;
    tmp.as_file().sync_all()?;
    ensure!(digest(tmp.path())? == plan.hash, "所选备份与记录不符");
    let src = Connection::open_with_flags(tmp.path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    verify(&src)?;
    let saved = tmp.into_temp_path().keep()?;
    let result = (|| -> Result<()> {
        create(writer, target, count).context("无法备份当前库，已中止恢复")?;
        copyDb(&src, writer)?;
        verify(writer).context("已写入，恢复后校验未通过")?;
        Ok(())
    })();
    drop(src);
    result.with_context(|| format!("恢复来源已保留在 {}", saved.display()))?;
    fs::remove_file(&saved).context("已恢复，临时副本未清理")?;
    Ok(())
}
