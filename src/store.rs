use serde_json::Value;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::config::{Config, Paths};
use crate::error::{Error, Result};

pub struct Oxigraph {
    exe: String,
    store: PathBuf,
    query_timeout: Duration,
    update_timeout: Duration,
}

struct RunResult {
    stdout: Vec<u8>,
}

impl Oxigraph {
    pub fn new(cfg: &Config, paths: &Paths) -> Self {
        Self {
            exe: cfg.oxigraph.clone(),
            store: paths.store.clone(),
            query_timeout: Duration::from_secs(cfg.query_timeout_s),
            update_timeout: Duration::from_secs(cfg.update_timeout_s),
        }
    }

    pub fn exe(&self) -> &str {
        &self.exe
    }

    pub fn store_path(&self) -> &Path {
        &self.store
    }

    pub fn version(&self) -> Result<String> {
        let out = self.run(vec!["--version".into()], None, Duration::from_secs(10))?;
        let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if text.is_empty() {
            return Err(Error::new(
                "E_OXIGRAPH",
                "oxigraph --version returned no output",
            ));
        }
        Ok(text)
    }

    pub fn count(&self) -> Result<i64> {
        let value = self.query_json("SELECT (COUNT(*) AS ?n) WHERE { ?s ?p ?o }")?;
        let raw = value
            .pointer("/results/bindings/0/n/value")
            .and_then(|v| v.as_str())
            .unwrap_or("0");
        raw.parse::<i64>()
            .map_err(|_| Error::new("E_OXIGRAPH", "cannot parse triple count"))
    }

    pub fn query_json(&self, query: &str) -> Result<Value> {
        let mut args = self.base_args("query");
        args.push("--results-format".into());
        args.push("application/sparql-results+json".into());
        let out = self.run(args, Some(query.to_string()), self.query_timeout)?;
        if out.stdout.is_empty() {
            return Err(Error::new("E_OXIGRAPH", "query returned no output"));
        }
        Ok(serde_json::from_slice(&out.stdout)?)
    }

    pub fn update(&self, update: &str) -> Result<()> {
        let args = self.base_args("update");
        self.run(args, Some(update.to_string()), self.update_timeout)?;
        Ok(())
    }

    pub fn optimize(&self) -> Result<()> {
        let args = self.base_args("optimize");
        self.run(args, None, self.update_timeout)?;
        Ok(())
    }

    pub fn backup(&self, dest: &Path) -> Result<()> {
        if dest.exists() {
            return Err(Error::new(
                "E_EXISTS",
                format!("backup destination already exists: {}", dest.display()),
            ));
        }
        self.optimize()?;
        let mut args = self.base_args("backup");
        args.push("--destination".into());
        args.push(dest.as_os_str().to_owned());
        self.run(args, None, self.update_timeout)?;
        Ok(())
    }

    pub fn dump_to_file(&self, dest: &Path, format: &str) -> Result<()> {
        let mut args = self.base_args("dump");
        args.push("--format".into());
        args.push(format.into());
        args.push("--file".into());
        args.push(dest.as_os_str().to_owned());
        self.run(args, None, self.update_timeout)?;
        Ok(())
    }

    pub fn dump_text(&self, format: &str) -> Result<String> {
        let mut args = self.base_args("dump");
        args.push("--format".into());
        args.push(format.into());
        let out = self.run(args, None, self.update_timeout)?;
        Ok(String::from_utf8_lossy(&out.stdout).to_string())
    }

    pub fn load_file(&self, file: &Path, format: &str) -> Result<()> {
        let mut args = self.base_args("load");
        args.push("--format".into());
        args.push(format.into());
        args.push("--file".into());
        args.push(file.as_os_str().to_owned());
        self.run(args, None, self.update_timeout)?;
        Ok(())
    }

    fn base_args(&self, command: &str) -> Vec<OsString> {
        vec![
            command.into(),
            "--location".into(),
            self.store.as_os_str().to_owned(),
        ]
    }

    fn run(
        &self,
        args: Vec<OsString>,
        input: Option<String>,
        timeout: Duration,
    ) -> Result<RunResult> {
        let mut cmd = Command::new(&self.exe);
        cmd.args(&args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| {
            Error::new(
                "E_OXIGRAPH",
                format!("cannot start oxigraph ({}): {e}", self.exe),
            )
            .hint("install oxigraph.exe, set --oxigraph, or put it at <home>/bin/oxigraph.exe")
        })?;

        let mut stdin = child.stdin.take();
        let input_thread = std::thread::spawn(move || {
            if let (Some(mut writer), Some(data)) = (stdin.take(), input) {
                let _ = writer.write_all(data.as_bytes());
            }
        });

        let mut stdout = child.stdout.take().expect("stdout pipe");
        let mut stderr = child.stderr.take().expect("stderr pipe");
        let out_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        });
        let err_thread = std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        });

        let start = Instant::now();
        let mut timed_out = false;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) => {
                    if start.elapsed() >= timeout {
                        let _ = child.kill();
                        let _ = child.wait();
                        timed_out = true;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(e) => {
                    let _ = child.kill();
                    return Err(Error::new("E_OXIGRAPH", format!("wait failed: {e}")));
                }
            }
        }

        let _ = input_thread.join();
        let stdout = out_thread.join().unwrap_or_default();
        let stderr = err_thread.join().unwrap_or_default();
        let status = child.wait()?;
        let stderr_text = String::from_utf8_lossy(&stderr).trim().to_string();

        if timed_out {
            return Err(Error::new(
                "E_TIMEOUT",
                format!("oxigraph exceeded {}s", timeout.as_secs()),
            )
            .extra("stderr", Value::String(stderr_text)));
        }
        if !status.success() {
            return Err(Error::new(
                "E_OXIGRAPH",
                if stderr_text.is_empty() {
                    format!("oxigraph exited with {status}")
                } else {
                    stderr_text
                },
            ));
        }

        Ok(RunResult { stdout })
    }
}
