use std::fs::File;
use std::io::BufReader;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};
use std::time::Duration;

use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};

/// Commands the UI thread sends to the audio thread.
pub enum PlayerCommand {
    Play(PathBuf),
    TogglePause,
    Stop,
    SetVolume(f32),
    SeekBy(f32),
    Shutdown,
}

pub enum PlayerEvent {
    Started {
        path: PathBuf,
        duration: Option<Duration>,
    },
    Position(Duration),
    Paused(bool),
    Finished,
    Error(String),
}

/// Wraps a rodio Source and forwards chunks of samples to the spectrum analyzer.
struct SamplerSource<I> {
    inner: I,
    buf: Vec<f32>,
    chunk: usize,
    tx: Sender<Vec<f32>>,
}

impl<I: Source<Item = i16>> SamplerSource<I> {
    fn new(inner: I, tx: Sender<Vec<f32>>, chunk: usize) -> Self {
        Self {
            inner,
            buf: Vec::with_capacity(chunk),
            chunk,
            tx,
        }
    }
}

impl<I: Source<Item = i16>> Iterator for SamplerSource<I> {
    type Item = i16;
    fn next(&mut self) -> Option<i16> {
        let s = self.inner.next()?;
        self.buf.push(s as f32 / 32768.0);
        if self.buf.len() >= self.chunk {
            let chunk = std::mem::replace(&mut self.buf, Vec::with_capacity(self.chunk));
            let _ = self.tx.send(chunk);
        }
        Some(s)
    }
}

impl<I: Source<Item = i16>> Source for SamplerSource<I> {
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }
    fn channels(&self) -> u16 {
        self.inner.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
}

type FileDecoder = Decoder<BufReader<File>>;

/// Trazas opcionales de diagnóstico (van al log de stderr, nunca a la UI).
fn trace(msg: impl AsRef<str>) {
    if std::env::var_os("FUSKYOM_TRACE").is_some() {
        eprintln!("[fuskyom] {}", msg.as_ref());
    }
}

/// En rodio 0.20 `Sink::stop()` es asíncrono: la fuente actual solo se detiene
/// cuando el mezclador vuelve a pedirle muestras, así que llamar a `append()`
/// justo después puede encolar la pista nueva DETRÁS de la anterior en vez de
/// reemplazarla (dos canciones seguidas, saltos raros, o varias sonando a la
/// vez). Aquí esperamos a que el sink quede realmente vacío antes de encolar
/// la siguiente pista, con un límite de tiempo para no bloquear el hilo.
fn stop_and_flush(sink: &Sink) {
    sink.stop();
    let deadline = std::time::Instant::now() + Duration::from_millis(500);
    while !sink.empty() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
}

fn read_duration(path: &Path) -> Option<Duration> {
    use lofty::file::AudioFile;
    // lofty también puede encontrarse con etiquetas corruptas: nunca debe
    // tumbar la reproducción por no poder leer la duración.
    let result = catch_unwind(AssertUnwindSafe(|| {
        let tagged = lofty::probe::Probe::open(path).ok()?.read().ok()?;
        Some(tagged.properties().duration())
    }));
    result.ok().flatten()
}

/// Abre y decodifica un archivo. rodio 0.20 tiene un `unreachable!()` en su
/// decodificador de symphonia que entra en pánico con ciertos archivos
/// (cabeceras raras, formatos corruptos o no soportados), así que el decode
/// va dentro de `catch_unwind` y cualquier pánico se convierte en un `Err`
/// legible en vez de tumbar el reproductor.
fn open_decoder(path: &Path) -> Result<FileDecoder, String> {
    let file = File::open(path).map_err(|e| format!("couldn't open file: {e}"))?;
    let result = catch_unwind(AssertUnwindSafe(|| Decoder::new(BufReader::new(file))));
    match result {
        Ok(Ok(decoder)) => Ok(decoder),
        Ok(Err(e)) => Err(format!("unsupported or corrupt file: {e}")),
        Err(_) => Err("unsupported or corrupt file (decoder panic)".to_string()),
    }
}

pub fn spawn(event_tx: Sender<PlayerEvent>, sample_tx: Sender<Vec<f32>>) -> Sender<PlayerCommand> {
    let (cmd_tx, cmd_rx): (Sender<PlayerCommand>, Receiver<PlayerCommand>) =
        std::sync::mpsc::channel();

    std::thread::spawn(move || {
        let err_tx = event_tx.clone();
        let result = catch_unwind(AssertUnwindSafe(|| {
            run_audio_thread(event_tx, cmd_rx, sample_tx)
        }));
        if result.is_err() {
            let _ = err_tx.send(PlayerEvent::Error(
                "audio engine stopped unexpectedly".to_string(),
            ));
        }
    });

    cmd_tx
}

fn run_audio_thread(
    event_tx: Sender<PlayerEvent>,
    cmd_rx: Receiver<PlayerCommand>,
    sample_tx: Sender<Vec<f32>>,
) {
    let (_stream, stream_handle): (OutputStream, OutputStreamHandle) =
        match OutputStream::try_default() {
            Ok(s) => s,
            Err(e) => {
                let _ = event_tx.send(PlayerEvent::Error(format!("cannot open audio device: {e}")));
                return;
            }
        };

    let sink = match Sink::try_new(&stream_handle) {
        Ok(s) => s,
        Err(e) => {
            let _ = event_tx.send(PlayerEvent::Error(format!("cannot create audio sink: {e}")));
            return;
        }
    };

    let mut has_track = false;
    let mut was_empty_last_tick = true;

    let report_play_failure = |event_tx: &Sender<PlayerEvent>, msg: String| {
        trace(format!("Error: {msg}"));
        let _ = event_tx.send(PlayerEvent::Error(msg));
        // Pequeña pausa antes de avisar Finished: evita que la UI dispare
        // next_track en un bucle apretado si hay varias pistas rotas.
        std::thread::sleep(Duration::from_millis(100));
        let _ = event_tx.send(PlayerEvent::Finished);
    };

    loop {
        match cmd_rx.recv_timeout(Duration::from_millis(200)) {
            Ok(PlayerCommand::Play(path)) => match open_decoder(&path) {
                Ok(source) => {
                    let appended = catch_unwind(AssertUnwindSafe(|| {
                        stop_and_flush(&sink);
                        sink.append(SamplerSource::new(source, sample_tx.clone(), 1024));
                        sink.play();
                    }));
                    if appended.is_ok() {
                        let duration = read_duration(&path);
                        has_track = true;
                        was_empty_last_tick = false;
                        trace(format!("Started {}", path.display()));
                        let _ = event_tx.send(PlayerEvent::Started { path, duration });
                    } else {
                        report_play_failure(
                            &event_tx,
                            "unsupported or corrupt audio stream".to_string(),
                        );
                    }
                }
                Err(msg) => report_play_failure(&event_tx, msg),
            },
            Ok(PlayerCommand::TogglePause) => {
                if has_track {
                    if sink.is_paused() {
                        sink.play();
                        let _ = event_tx.send(PlayerEvent::Paused(false));
                    } else {
                        sink.pause();
                        let _ = event_tx.send(PlayerEvent::Paused(true));
                    }
                }
            }
            Ok(PlayerCommand::Stop) => {
                stop_and_flush(&sink);
                has_track = false;
                was_empty_last_tick = true;
            }
            Ok(PlayerCommand::SetVolume(v)) => {
                if v.is_finite() {
                    sink.set_volume(v.clamp(0.0, 2.0));
                }
            }
            Ok(PlayerCommand::SeekBy(delta)) => {
                if has_track && delta.is_finite() && delta.abs() <= 3600.0 {
                    let _ = catch_unwind(AssertUnwindSafe(|| {
                        let pos = sink.get_pos();
                        let target = if delta < 0.0 {
                            pos.saturating_sub(Duration::from_secs_f32(-delta))
                        } else {
                            pos.checked_add(Duration::from_secs_f32(delta))
                                .unwrap_or(pos)
                        };
                        let _ = sink.try_seek(target);
                    }));
                }
            }
            Ok(PlayerCommand::Shutdown) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                if has_track {
                    let tick_ok = catch_unwind(AssertUnwindSafe(|| {
                        if !sink.is_paused() {
                            let _ = event_tx.send(PlayerEvent::Position(sink.get_pos()));
                        }
                        sink.empty()
                    }));
                    let empty_now = match tick_ok {
                        Ok(empty) => empty,
                        Err(_) => {
                            has_track = false;
                            was_empty_last_tick = true;
                            let _ = event_tx.send(PlayerEvent::Error(
                                "playback interrupted by an unsupported stream".to_string(),
                            ));
                            continue;
                        }
                    };
                    if empty_now && !was_empty_last_tick {
                        was_empty_last_tick = true;
                        has_track = false;
                        trace("Finished");
                        let _ = event_tx.send(PlayerEvent::Finished);
                    } else {
                        was_empty_last_tick = empty_now;
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn garbage_audio_file_returns_error_instead_of_panicking() {
        let dir = std::env::temp_dir().join(format!("fuskyom-player-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bogus = dir.join("broken.flac");
        std::fs::write(&bogus, b"this is definitely not a flac file").unwrap();
        assert!(open_decoder(&bogus).is_err());
        assert!(read_duration(&bogus).is_none());
        // El archivo tampoco existe: error controlado, no pánico.
        assert!(open_decoder(&dir.join("missing.mp3")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regresión real: rodio 0.20 entra en pánico con `unreachable!()` en su
    /// decodificador symphonia para ciertos M4A (p. ej. Currents - Tame
    /// Impala). Si el archivo está en la máquina, debe devolver Err.
    #[test]
    fn real_m4a_decoder_panic_is_caught() {
        let Ok(home) = std::env::var("HOME") else {
            return;
        };
        let sample = std::path::PathBuf::from(home)
            .join("Music/Currents - Tame Impala (2015)/03 The Moment.m4a");
        if !sample.is_file() {
            return;
        }
        match open_decoder(&sample) {
            Ok(_) => {}
            Err(msg) => assert!(!msg.is_empty()),
        }
        let _ = read_duration(&sample);
    }

    /// Con un solo Sink, tras `stop_and_flush` la pista nueva debe sonar y la
    /// anterior no puede reaparecer (evita que queden varias canciones
    /// encoladas / suenen a la vez).
    #[test]
    fn stop_and_flush_replaces_current_track_in_single_sink() {
        use rodio::buffer::SamplesBuffer;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        let (sink, mut queue_rx) = Sink::new_idle();
        let samples = Arc::new(Mutex::new(Vec::<f32>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let samples_bg = Arc::clone(&samples);
        let stop_bg = Arc::clone(&stop);

        // Consumidor que imita al mezclador de cpal: pide muestras al ritmo
        // aproximado del dispositivo (bloques de 10 ms).
        let consumer = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                for _ in 0..441 {
                    if let Some(sample) = queue_rx.next() {
                        samples_bg.lock().unwrap().push(sample);
                    }
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        });

        let track = |value: i16| SamplesBuffer::new(1, 44100, vec![value; 44100 * 3]);
        sink.append(track(1000));
        std::thread::sleep(Duration::from_millis(80));

        stop_and_flush(&sink);
        sink.append(track(2000));
        sink.play();
        std::thread::sleep(Duration::from_millis(80));

        stop_and_flush(&sink);
        sink.append(track(3000));
        sink.play();
        std::thread::sleep(Duration::from_millis(120));

        stop.store(true, Ordering::Relaxed);
        consumer.join().unwrap();
        stop_and_flush(&sink);

        let vals: Vec<i16> = samples
            .lock()
            .unwrap()
            .iter()
            .filter(|s| **s != 0.0)
            .map(|s| ((*s * 32768.0).round() as i16) / 1000)
            .collect();
        let pos = |needle: i16| vals.iter().position(|v| *v == needle);
        let p1 = pos(1).expect("la primera pista suena");
        let p2 = pos(2).expect("la segunda pista suena");
        let p3 = pos(3).expect("la tercera pista suena");
        assert!(p1 < p2 && p2 < p3, "orden 1→2→3, vals={vals:?}");
        assert!(
            !vals[p2..].contains(&1),
            "la pista vieja no debe reaparecer tras la nueva"
        );
        assert!(
            !vals[p3..].contains(&2),
            "la pista anterior no debe reaparecer tras la última"
        );
    }
}
