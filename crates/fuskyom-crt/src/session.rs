//! PTY + vt100 parser en hilo lector. Portable a Unix (pty) y Windows (ConPTY).

use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use vt100::Parser;

pub struct PtySession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    pub parser: Arc<Mutex<Parser>>,
    /// Bytes recibidos del PTY (diagnóstico).
    pub bytes: Arc<AtomicU64>,
    /// El lector vio EOF / error (diagnóstico).
    pub eof: Arc<AtomicBool>,
    /// Primeros bytes crudos recibidos (diagnóstico Windows).
    pub first_bytes: Arc<Mutex<Vec<u8>>>,
}

impl PtySession {
    pub fn spawn(
        program: &str,
        args: &[String],
        cols: u16,
        rows: u16,
        scrollback: usize,
    ) -> anyhow::Result<Self> {
        let pty = native_pty_system();
        let pair = pty.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        })?;
        // Tomar lector/escritor antes de lanzar al hijo para no perder los
        // primeros bytes (importante en ConPTY/Windows).
        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;

        let mut cmd = CommandBuilder::new(program);
        for a in args {
            cmd.arg(a);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        // El front-end CRT es la única instancia; evita que el hijo se niegue a
        // arrancar por el lock de instancia única del fuskyom padre.
        cmd.env("FUSKYOM_ALLOW_MULTI", "1");
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);

        let parser = Arc::new(Mutex::new(Parser::new(rows, cols, scrollback)));
        let bytes = Arc::new(AtomicU64::new(0));
        let eof = Arc::new(AtomicBool::new(false));
        let first_bytes = Arc::new(Mutex::new(Vec::new()));

        let parser_bg = Arc::clone(&parser);
        let bytes_bg = Arc::clone(&bytes);
        let eof_bg = Arc::clone(&eof);
        let first_bg = Arc::clone(&first_bytes);
        std::thread::Builder::new()
            .name("pty-reader".into())
            .spawn(move || {
                let mut buf = [0u8; 16384];
                loop {
                    match reader.read(&mut buf) {
                        Ok(0) => {
                            eof_bg.store(true, Ordering::Relaxed);
                            crate::log_line("pty: EOF del lector");
                            break;
                        }
                        Ok(n) => {
                            let total = bytes_bg.fetch_add(n as u64, Ordering::Relaxed) + n as u64;
                            if total == n as u64 {
                                let sample = &buf[..n.min(400)];
                                let escaped =
                                    format!("{:?}", String::from_utf8_lossy(sample));
                                crate::log_line(&format!(
                                    "pty: primeros {} bytes: {}",
                                    sample.len(),
                                    escaped
                                ));
                                if let Ok(mut fb) = first_bg.lock() {
                                    fb.extend_from_slice(sample);
                                }
                            }
                            if let Ok(mut p) = parser_bg.lock() {
                                p.process(&buf[..n]);
                            }
                        }
                        Err(e) => {
                            eof_bg.store(true, Ordering::Relaxed);
                            crate::log_line(&format!("pty: error de lectura: {e}"));
                            break;
                        }
                    }
                }
            })
            .ok();

        Ok(Self {
            master: pair.master,
            writer,
            child,
            parser,
            bytes,
            eof,
            first_bytes,
        })
    }

    pub fn write(&mut self, bytes: &[u8]) {
        if let Err(e) = self.writer.write_all(bytes) {
            crate::log_line(&format!("pty: error de escritura: {e}"));
            return;
        }
        let _ = self.writer.flush();
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        if let Err(e) = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            crate::log_line(&format!("pty: error de resize {cols}x{rows}: {e}"));
        }
        if let Ok(mut p) = self.parser.lock() {
            p.set_size(rows, cols);
        }
    }

    pub fn child_pid(&self) -> Option<u32> {
        self.child.process_id()
    }

    /// Devuelve el código de salida si el hijo ya terminó.
    pub fn poll_exit(&mut self) -> Option<u32> {
        match self.child.try_wait() {
            Ok(Some(st)) => Some(st.exit_code()),
            Ok(None) => None,
            Err(e) => {
                crate::log_line(&format!("pty: error en try_wait: {e}"));
                None
            }
        }
    }
}

impl Drop for PtySession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
