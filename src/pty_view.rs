//! A viewer never owns the shell. Its exclusive write lease is released on exit.
use anyhow::Result;
use crossterm::{
    cursor,
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    execute, terminal,
};
use jcode::background::terminal::{Manual, Shell};
use std::{
    io::{Write, stdout},
    time::Duration,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(stdout(), cursor::Show, terminal::LeaveAlternateScreen);
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Status {
    Running,
    Exited(i32),
    Unknown,
}

fn fit(s: &str, width: usize) -> String {
    let mut left = width;
    s.chars()
        .filter(|c| !c.is_control())
        .take_while(|c| {
            let Some(n) = left.checked_sub(c.width().unwrap_or(0)) else {
                return false;
            };
            left = n;
            true
        })
        .collect()
}

#[derive(Default)]
struct Draft {
    line: String,
    needs_check: bool,
}

impl Draft {
    fn edit(&mut self, key: KeyCode) -> bool {
        if self.needs_check {
            if key == KeyCode::F(7) {
                self.needs_check = false;
            }
            return false;
        }
        match key {
            KeyCode::Char(c) => self.line.push(c),
            KeyCode::Backspace => {
                self.line.pop();
            }
            KeyCode::Enter => return true,
            _ => (),
        }
        false
    }

    fn submitted(&mut self, result: Result<()>) {
        // Transport errors may contain the submitted command.
        self.needs_check = result.is_err();
        if !self.needs_check {
            self.line.clear();
        }
    }

    fn mask(&self, width: usize) -> String {
        "*".repeat(self.line.chars().take(width).count())
    }
}

fn header(address: &str, status: Status, draft: Option<&Draft>, width: usize) -> String {
    let label = match status {
        Status::Exited(0) => "已完成 · 0  Esc 关闭".to_owned(),
        Status::Exited(code) => format!("失败 {code} Esc关闭"),
        Status::Unknown => "结果未知  Esc 关闭".to_owned(),
        Status::Running if draft.is_some_and(|d| d.needs_check) => {
            "结果未知 F7已核对 Esc交还".to_owned()
        }
        Status::Running if draft.is_some() => "手动 Enter发送 Esc交还".to_owned(),
        Status::Running if width >= 40 => "运行中  F6 或输入接管  Esc 关闭".to_owned(),
        Status::Running => "运行中 F6接管 Esc关闭".to_owned(),
    };
    if address.width() + 3 + label.width() <= width {
        format!("{address} | {label}")
    } else {
        fit(&label, width)
    }
}

pub async fn view(task: &str) -> Result<()> {
    let mut shell = Shell::latest(task)?;
    let _viewer = shell.claim_viewer()?;
    terminal::enable_raw_mode()?;
    let _restore = Restore;
    let mut out = stdout();
    execute!(out, terminal::EnterAlternateScreen, cursor::Hide)?;
    // Releasing the lease also discards its draft and retry state.
    let mut manual: Option<(Manual, Draft)> = None;
    let mut notice = String::new();
    let mut previous = String::new();
    let mut text = String::new();
    let mut status = Status::Running;
    let mut disconnected = false;
    loop {
        if !event::poll(Duration::ZERO)? {
            let latest = Shell::latest(task)?;
            if latest.task != shell.task {
                manual = None;
                text.clear();
                notice.clear();
                status = Status::Running;
                shell = latest;
            }
            match shell.view().await {
                Ok(s) => {
                    disconnected = false;
                    text = s;
                }
                Err(_) => {
                    disconnected = true;
                    if matches!(shell.live().await, Ok(false)) && status == Status::Running {
                        status = Status::Unknown;
                    }
                }
            }
        }
        // Check even when keystrokes are queued. The shell survives completion.
        if !matches!(status, Status::Exited(_)) {
            match shell.receipt_code() {
                Ok(Some(code)) => status = Status::Exited(code),
                Err(_) => status = Status::Unknown,
                Ok(None) => (),
            }
        }
        if status != Status::Running {
            manual = None;
            notice.clear();
        }
        let (cols, rows) = terminal::size()?;
        let width = cols.saturating_sub(1) as usize;
        let draft = manual.as_ref().map(|(_, draft)| draft);
        let mut frame = header(&shell.address, status, draft, width);
        let count = rows.saturating_sub(3) as usize;
        for row in text
            .lines()
            .skip(text.lines().count().saturating_sub(count))
        {
            frame.push_str("\r\n");
            frame.push_str(&fit(row, width));
        }
        frame.push_str("\r\n");
        let hint = match status {
            Status::Unknown => "请核对结果，勿重复执行",
            Status::Running if disconnected => "读取中断，正在重试",
            Status::Running if draft.is_some_and(|d| d.needs_check) => "请先核对输出",
            _ => &notice,
        };
        frame.push_str(&fit(
            &format!(
                "{hint} {}",
                draft.map_or_else(String::new, |d| d.mask(width))
            ),
            width,
        ));
        if frame != previous {
            execute!(
                out,
                cursor::MoveTo(0, 0),
                terminal::Clear(terminal::ClearType::All)
            )?;
            out.write_all(frame.as_bytes())?;
            out.flush()?;
            previous = frame;
        }
        if !event::poll(Duration::from_millis(300))? {
            continue;
        }
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        notice.clear();
        if key.code == KeyCode::Esc {
            if manual.take().is_none() {
                break;
            }
            continue;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('c') {
                break;
            }
            continue;
        }
        if status != Status::Running || disconnected {
            continue;
        }
        if manual.is_none() && matches!(key.code, KeyCode::F(6) | KeyCode::Char(_)) {
            match shell.take() {
                Ok(m) => manual = Some((m, Draft::default())),
                Err(e) => {
                    notice = e.to_string();
                    continue;
                }
            }
        }
        if let Some((owner, draft)) = &mut manual {
            if draft.edit(key.code) {
                let result = owner.submit(&draft.line).await;
                draft.submitted(result);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failed_submit_requires_check_before_each_retry() {
        let mut draft = Draft::default();
        for c in "密abc".chars() {
            assert!(!draft.edit(KeyCode::Char(c)));
        }
        assert!(draft.edit(KeyCode::Enter));
        for _ in 0..2 {
            draft.submitted(Err(anyhow::anyhow!("send failed: 密abc")));
            for key in [
                KeyCode::Enter,
                KeyCode::Enter,
                KeyCode::Backspace,
                KeyCode::Char('x'),
                KeyCode::F(6),
            ] {
                assert!(!draft.edit(key));
            }
            assert_eq!(draft.line, "密abc");
            assert_eq!(draft.mask(25), "****");
            assert_eq!(
                header("t3jt", Status::Running, Some(&draft), 25),
                "结果未知 F7已核对 Esc交还"
            );
            assert!(!draft.edit(KeyCode::F(7)));
            assert!(header("t3jt", Status::Running, Some(&draft), 25).contains("Enter"));
            assert!(draft.edit(KeyCode::Enter));
        }
        draft.submitted(Ok(()));
        assert!(draft.line.is_empty() && !draft.needs_check);
    }

    #[test]
    fn controls_and_results_fit() {
        for width in [25, 41, 79] {
            for (status, manual, hint) in [
                (Status::Running, false, "F6"),
                (Status::Running, true, "Enter"),
                (Status::Exited(0), false, "完成"),
                (Status::Exited(17), false, "失败 17"),
                (Status::Exited(i32::MIN), false, "-2147483648"),
                (Status::Unknown, false, "未知"),
            ] {
                let row = header("t3jt", status, manual.then(Draft::default).as_ref(), width);
                assert!(
                    row.width() <= width && row.contains(hint) && row.contains("Esc"),
                    "{row}"
                );
            }
        }
    }
    #[test]
    fn output_uses_cell_width() {
        assert_eq!(fit("a\t中b", 3), "a中");
        assert_eq!(fit("a中文", 4), "a中");
    }
}
