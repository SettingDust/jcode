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
struct Restore;
impl Drop for Restore {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let _ = execute!(stdout(), cursor::Show, terminal::LeaveAlternateScreen);
    }
}
pub async fn view(task: &str) -> Result<()> {
    let mut shell = Shell::latest(task)?;
    terminal::enable_raw_mode()?;
    let _restore = Restore;
    let mut out = stdout();
    execute!(out, terminal::EnterAlternateScreen, cursor::Hide)?;
    let mut manual: Option<Manual> = None;
    let mut line = String::new();
    let mut notice = String::new();
    let mut previous = String::new();
    let mut text = String::new();
    loop {
        if !event::poll(Duration::ZERO)? {
            shell = Shell::latest(task)?;
            match shell.view().await {
                Ok(s) => text = s,
                Err(e) => {
                    writeln!(out, "{e}")?;
                    return Ok(());
                }
            }
        }
        let (cols, rows) = terminal::size()?;
        let fit = |s: &str| {
            s.chars()
                .filter(|c| !c.is_control())
                .take(cols.saturating_sub(1) as usize)
                .collect::<String>()
        };
        let mode = if manual.is_some() {
            "Manual · Enter send · Esc return"
        } else {
            "Observe · F6 or type to take control · Esc close"
        };
        let mut frame = fit(&format!("{} | {mode}", shell.address));
        let count = rows.saturating_sub(3) as usize;
        for row in text
            .lines()
            .skip(text.lines().count().saturating_sub(count))
        {
            frame.push_str("\r\n");
            frame.push_str(&fit(row));
        }
        frame.push_str("\r\n");
        frame.push_str(&fit(&format!(
            "{notice} {}",
            "*".repeat(line.chars().count())
        )));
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
            line.clear();
            continue;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            if key.code == KeyCode::Char('c') {
                break;
            }
            continue;
        }
        if manual.is_none() && matches!(key.code, KeyCode::F(6) | KeyCode::Char(_)) {
            match shell.take() {
                Ok(m) => manual = Some(m),
                Err(e) => {
                    notice = e.to_string();
                    continue;
                }
            }
        }
        if let Some(owner) = &manual {
            match key.code {
                KeyCode::Char(c) => line.push(c),
                KeyCode::Backspace => {
                    line.pop();
                }
                KeyCode::Enter => {
                    if let Err(e) = owner.submit(&line).await {
                        notice = e.to_string()
                    }
                    line.clear();
                }
                _ => (),
            }
        }
    }
    Ok(())
}
