use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::thread;

use crate::error::{RecoveryError, Result};

#[derive(Debug, Clone)]
pub struct CommandOutput {
    pub status_code: Option<i32>,
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Default)]
pub struct CommandRunner {
    pub dry_run: bool,
}

impl CommandRunner {
    pub fn new(dry_run: bool) -> Self {
        Self { dry_run }
    }

    pub fn format_command(program: &str, args: &[&str]) -> String {
        if args.is_empty() {
            program.to_string()
        } else {
            format!("{} {}", program, args.join(" "))
        }
    }

    /// Execute a command and capture stdout/stderr.
    pub fn run_capture(&self, program: &str, args: &[&str]) -> Result<CommandOutput> {
        let cmd_str = Self::format_command(program, args);
        let output = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .output()
            .map_err(|source| RecoveryError::Io {
                path: cmd_str.clone(),
                source,
            })?;

        Ok(CommandOutput {
            status_code: output.status.code(),
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        })
    }

    /// Execute a command and fail if it exits with a non-zero status.
    pub fn run_checked(&self, program: &str, args: &[&str]) -> Result<CommandOutput> {
        let out = self.run_capture(program, args)?;
        if !out.success {
            let detail = if !out.stderr.trim().is_empty() {
                out.stderr.trim().to_string()
            } else if !out.stdout.trim().is_empty() {
                out.stdout.trim().to_string()
            } else {
                format!("exit code {:?}", out.status_code)
            };
            return Err(RecoveryError::CommandFailed {
                command: Self::format_command(program, args),
                detail,
            });
        }
        Ok(out)
    }

    /// Execute a command streaming stdout/stderr lines to `on_line`.
    /// When `dry_run` is enabled, logs the command without executing it.
    pub fn run_streaming<F>(&self, program: &str, args: &[&str], mut on_line: F) -> Result<()>
    where
        F: FnMut(bool, String),
    {
        let cmd_str = Self::format_command(program, args);
        if self.dry_run {
            on_line(false, format!("[dry-run] {cmd_str}"));
            return Ok(());
        }

        let mut child = Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|source| RecoveryError::Io {
                path: cmd_str.clone(),
                source,
            })?;

        let (tx, rx) = mpsc::channel::<(bool, String)>();

        let stdout_handle = child.stdout.take().map(|stdout| {
            let tx = tx.clone();
            thread::spawn(move || {
                for line in BufReader::new(stdout).lines().map_while(std::result::Result::ok) {
                    if tx.send((false, line)).is_err() {
                        break;
                    }
                }
            })
        });

        let stderr_handle = child.stderr.take().map(|stderr| {
            let tx = tx.clone();
            thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(std::result::Result::ok) {
                    if tx.send((true, line)).is_err() {
                        break;
                    }
                }
            })
        });

        drop(tx);

        for (is_stderr, line) in rx {
            on_line(is_stderr, line);
        }

        if let Some(h) = stdout_handle {
            let _ = h.join();
        }
        if let Some(h) = stderr_handle {
            let _ = h.join();
        }

        let status = child.wait().map_err(|source| RecoveryError::Io {
            path: cmd_str.clone(),
            source,
        })?;

        if !status.success() {
            return Err(RecoveryError::CommandFailed {
                command: cmd_str,
                detail: format!("exit code {:?}", status.code()),
            });
        }

        Ok(())
    }
}
