use crate::session::{Action::*, Session};
use anyhow::Result;
use std::{
    sync::mpsc,
    thread::{Builder, JoinHandle},
};

// The worker owns the entire live session, including the SQLite connections.
// There is no second copy of the grid, transaction or undo stack.
pub struct Job {
    thread: JoinHandle<Session>,
    interrupt: Option<rusqlite::InterruptHandle>,
    pub label: &'static str,
    cancelled: bool,
    pub navigation: bool,
}
impl Job {
    pub fn cancellable(&self) -> bool {
        self.interrupt.is_some()
    }
    pub fn cancel(&mut self) {
        if let Some(h) = &self.interrupt {
            h.interrupt();
            self.cancelled = true;
        }
    }
}
impl Session {
    fn background(
        &mut self,
        label: &'static str,
        read: bool,
        task: impl FnOnce(&mut Session) + Send + 'static,
    ) {
        if self.job.is_some() {
            return;
        }
        let interrupt = if read {
            self.db.as_ref().map(|d| {
                if let Some(scope) = self.form.as_ref().and_then(|f| f.scope)
                    && let Ok(conn) = d.exportDb(scope.preview)
                {
                    return conn.get_interrupt_handle();
                }
                d.interrupt()
            })
        } else {
            None
        };
        let (tx, rx) = mpsc::channel::<Session>();
        let thread = Builder::new().name("sqliteWorker".into()).spawn(move || {
            let mut state = rx.recv().expect("worker requires a session");
            task(&mut state);
            state
        });
        match thread {
            Ok(thread) => {
                tx.send(std::mem::take(self)).expect("worker ready");
                self.job = Some(Job {
                    thread,
                    interrupt,
                    label,
                    cancelled: false,
                    navigation: false,
                });
            }
            Err(e) => self.error = e.to_string(),
        }
    }
    pub fn poll(&mut self) -> bool {
        if let Some(job) = self.job.as_mut() {
            if !job.thread.is_finished() {
                if job.cancelled {
                    job.cancel()
                }
                return true;
            }
            let job = self.job.take().unwrap();
            match job.thread.join() {
                Ok(state) => {
                    *self = state;
                    if job.cancelled && !self.error.is_empty() {
                        self.error = if self.form.as_ref().is_some_and(|f| f.scope.is_some()) {
                            "已取消导出"
                        } else {
                            "已取消查询"
                        }
                        .into()
                    }
                }
                Err(_) => self.error = "工作线程意外中止，请重新打开并检查文件".into(),
            }
        }
        false
    }
    pub fn browse(&mut self, f: impl FnOnce(&mut Self) -> Result<()> + Send + 'static) {
        self.background("正在读取数据", true, move |s| s.run(f));
        if let Some(job) = &mut self.job {
            job.navigation = true;
        }
    }
    pub fn runDraft(&mut self) {
        self.ask(Query);
        if self.form.as_ref().is_some_and(|f| f.action == Query) {
            self.background("正在查询", true, |s| {
                s.submit();
                // The pinned editor keeps the draft on error.
                s.form = None;
            });
        }
    }
    pub fn submitInteractive(&mut self) {
        let Some(f) = self.form.as_ref() else { return };
        match f.action {
            Query | Filter | Plan => self.background("正在查询", true, Session::submit),
            Confirm => self.background("正在校验备份并写入", false, Session::submit),
            ExportConfirm if f.scope.is_some() => {
                self.background("正在导出 CSV", true, Session::submit)
            }
            CsvImport | CsvExport | CsvTable | ExportConfirm => {
                self.background("正在处理文件", false, Session::submit)
            }
            BackupList => self.background("正在核验并打开只读备份", false, Session::submit),
            Edit | Insert | Delete | Write | Script | Fill | Paste | BlobImport | CsvPreview
            | Column | Table | Index | RenameColumn | RenameTable | DropColumn
            | DropDependencies | DropTable | DropIndex => {
                self.background("正在暂存修改", false, Session::submit)
            }
            _ => self.submit(),
        }
    }
}
