use anyhow::{Context, Result, ensure};
use std::{
    env, fs,
    io::{ErrorKind, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

pub const DEFAULT: usize = 3;

pub fn path() -> Option<PathBuf> {
    let absolute = |key: &str| {
        env::var_os(key)
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    };
    #[cfg(windows)]
    let root =
        absolute("APPDATA").or_else(|| absolute("USERPROFILE").map(|p| p.join("AppData/Roaming")));
    #[cfg(not(windows))]
    let root = absolute("XDG_CONFIG_HOME").or_else(|| absolute("HOME").map(|p| p.join(".config")));
    root.map(|p| p.join("SQLitiLite").join("settings.ini"))
}

pub fn load(path: &Path) -> Result<usize> {
    let meta = match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(DEFAULT),
        other => other?,
    };
    ensure!(meta.is_file() && meta.len() <= 128, "设置文件异常");
    let data = fs::read_to_string(path)?;
    let n = data
        .trim()
        .strip_prefix("backupCount=")
        .context("无法识别设置文件")?
        .parse::<usize>()?;
    ensure!((1..=9).contains(&n), "备份代数应为 1 到 9");
    Ok(n)
}

pub fn save(path: &Path, count: usize) -> Result<()> {
    ensure!((1..=9).contains(&count), "备份代数应为 1 到 9");
    load(path)?; // Never replace an unrelated or damaged file.
    let dir = path.parent().context("无法定位设置目录")?;
    fs::create_dir_all(dir)?;
    let mut tmp = NamedTempFile::new_in(dir)?;
    writeln!(tmp, "backupCount={count}")?;
    tmp.as_file().sync_all()?;
    tmp.persist(path)?;
    Ok(())
}
