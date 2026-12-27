//! Osciloscopio propio de FUSKYOM.
//!
//! Un adaptador [`SampleTap`] envuelve la fuente de audio y deja pasar las
//! muestras intactas (el DSP de reproducción no cambia ni un bit) mientras
//! copia bloques normalizados a un anillo compartido. El hilo de audio jamás
//! espera un lock: si la UI está leyendo, ese bloque se descarta porque esto es
//! solo visualización. La UI extrae un *snapshot* del anillo, lo dispara con un
//! cruce por cero ascendente (así la onda queda quieta en pantalla) y lo dibuja.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::Source;

/// 2^17 muestras f32 (≈0.5 MB): sobra para ~1.5 s estéreo a 44.1 kHz y deja
/// margen de sobra para estabilizar el disparo del osciloscopio.
const RING_CAPACITY: usize = 1 << 17;
/// Muestras que acumula el tap antes de publicar un bloque (~23 ms a 44.1 kHz).
const TAP_CHUNK: usize = 1024;
/// Ventana por defecto en milisegundos que representa el osciloscopio.
pub const WINDOW_MS: u32 = 40;

/// Anillo compartido entre el hilo de audio (escritor) y la UI (lector).
pub struct ScopeBuffer {
    ring: Mutex<VecDeque<f32>>,
    sample_rate: AtomicU32,
    channels: AtomicU16,
}

impl Default for ScopeBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl ScopeBuffer {
    pub fn new() -> Self {
        Self {
            ring: Mutex::new(VecDeque::with_capacity(RING_CAPACITY)),
            sample_rate: AtomicU32::new(44_100),
            channels: AtomicU16::new(2),
        }
    }

    pub fn new_handle() -> Arc<Self> {
        Arc::new(Self::new())
    }

    pub fn sample_rate(&self) -> u32 {
        match self.sample_rate.load(Ordering::Relaxed) {
            0 => 44_100,
            r => r,
        }
    }

    pub fn channels(&self) -> u16 {
        self.channels.load(Ordering::Relaxed).max(1)
    }

    /// Publica un bloque de muestras interleaved ya normalizadas (solo hilo de
    /// audio). `try_lock` garantiza que nunca se bloquea la reproducción.
    fn push_block(&self, block: &[f32], sample_rate: u32, channels: u16) {
        if block.is_empty() {
            return;
        }
        self.sample_rate
            .store(sample_rate.max(1), Ordering::Relaxed);
        self.channels.store(channels.max(1), Ordering::Relaxed);
        let Ok(mut ring) = self.ring.try_lock() else {
            return;
        };
        if block.len() >= RING_CAPACITY {
            ring.clear();
            ring.extend(&block[block.len() - RING_CAPACITY..]);
            return;
        }
        let overflow = (ring.len() + block.len()).saturating_sub(RING_CAPACITY);
        for _ in 0..overflow {
            ring.pop_front();
        }
        ring.extend(block);
    }

    /// Últimas `max_frames` tramas mezcladas a mono, con sus métricas.
    pub fn snapshot(&self, max_frames: usize) -> ScopeSnapshot {
        let channels = self.channels() as usize;
        let sample_rate = self.sample_rate();
        let want = max_frames.max(1) * channels;
        let interleaved: Vec<f32> = {
            let Ok(ring) = self.ring.lock() else {
                return ScopeSnapshot::empty(sample_rate, channels as u16);
            };
            let start = ring.len().saturating_sub(want);
            ring.iter().skip(start).copied().collect()
        };
        let mut samples = Vec::with_capacity(interleaved.len() / channels + 1);
        for frame in interleaved.chunks_exact(channels) {
            let sum: f32 = frame.iter().sum();
            samples.push(sum / channels as f32);
        }
        ScopeSnapshot::from_mono(samples, sample_rate, channels as u16)
    }
}

/// Foto inmutable del audio reciente, lista para analizar y dibujar.
#[derive(Debug, Clone)]
pub struct ScopeSnapshot {
    /// Muestras mono (promedio de canales), en orden cronológico.
    pub samples: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    /// Amplitud máxima (valor absoluto) del snapshot, 0.0..=1.0.
    pub peak: f32,
    /// Valor eficaz (RMS) del snapshot.
    pub rms: f32,
}

impl ScopeSnapshot {
    pub fn empty(sample_rate: u32, channels: u16) -> Self {
        Self {
            samples: Vec::new(),
            sample_rate,
            channels,
            peak: 0.0,
            rms: 0.0,
        }
    }

    fn from_mono(samples: Vec<f32>, sample_rate: u32, channels: u16) -> Self {
        let peak = samples.iter().fold(0.0f32, |acc, s| acc.max(s.abs()));
        let rms = if samples.is_empty() {
            0.0
        } else {
            (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
        };
        Self {
            samples,
            sample_rate,
            channels,
            peak,
            rms,
        }
    }

    pub fn has_signal(&self) -> bool {
        self.rms > 1e-4
    }

    /// Recorta una ventana de `frames` muestras alineada con un cruce por cero
    /// ascendente (disparo tipo osciloscopio). Si no hay cruce, devuelve las
    /// últimas `frames` muestras tal cual.
    pub fn triggered(&self, frames: usize) -> Vec<f32> {
        let frames = frames.max(2);
        let len = self.samples.len();
        if len < 2 {
            return Vec::new();
        }
        let frames = frames.min(len);
        let latest_start = len - frames;
        let earliest_start = latest_start.saturating_sub(frames / 2);
        for i in (earliest_start + 1)..=latest_start {
            if self.samples[i - 1] <= 0.0 && self.samples[i] > 0.0 {
                return self.samples[i..i + frames].to_vec();
            }
        }
        self.samples[latest_start..].to_vec()
    }

    /// Número de muestras que ocupa la ventana de visualización a `ms`.
    pub fn frames_for_ms(&self, ms: u32) -> usize {
        ((self.sample_rate as u64 * ms as u64) / 1000).clamp(64, 8192) as usize
    }
}

/// dBFS a partir de una amplitud 0..=1; `None` si no hay señal.
pub fn dbfs(amplitude: f32) -> Option<f32> {
    if amplitude <= 1e-6 {
        None
    } else {
        Some((20.0 * amplitude.log10()).clamp(-96.0, 0.0))
    }
}

/// Etiqueta compacta de frecuencia: 44100 → "44.1 kHz".
pub fn fmt_rate(rate: u32) -> String {
    let khz = rate as f32 / 1000.0;
    if (khz - khz.round()).abs() < 0.05 {
        format!("{} kHz", khz.round() as u32)
    } else {
        format!("{khz:.1} kHz")
    }
}

/// Envolvente (mínimo, máximo) por columna: conserva los picos para que el
/// trazo braille se vea como un osciloscopio de verdad y no como un promedio.
pub fn envelope(samples: &[f32], columns: usize) -> Vec<(f32, f32)> {
    let columns = columns.max(1);
    if samples.is_empty() {
        return vec![(0.0, 0.0); columns];
    }
    let mut out = Vec::with_capacity(columns);
    for col in 0..columns {
        let start = col * samples.len() / columns;
        let end = ((col + 1) * samples.len() / columns)
            .max(start + 1)
            .min(samples.len());
        let mut lo = f32::INFINITY;
        let mut hi = f32::NEG_INFINITY;
        for &s in &samples[start..end] {
            lo = lo.min(s);
            hi = hi.max(s);
        }
        if !lo.is_finite() {
            lo = 0.0;
        }
        if !hi.is_finite() {
            hi = 0.0;
        }
        out.push((lo.clamp(-1.0, 1.0), hi.clamp(-1.0, 1.0)));
    }
    out
}

/// Niveles (pico, rms) por barra: alimenta las barras y el sparkline reales.
pub fn levels(samples: &[f32], bins: usize) -> Vec<(f32, f32)> {
    let bins = bins.max(1);
    if samples.is_empty() {
        return vec![(0.0, 0.0); bins];
    }
    let mut out = Vec::with_capacity(bins);
    for bin in 0..bins {
        let start = bin * samples.len() / bins;
        let end = ((bin + 1) * samples.len() / bins)
            .max(start + 1)
            .min(samples.len());
        let slice = &samples[start..end];
        let peak = slice.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let rms = (slice.iter().map(|s| s * s).sum::<f32>() / slice.len().max(1) as f32).sqrt();
        out.push((peak.clamp(0.0, 1.0), rms.clamp(0.0, 1.0)));
    }
    out
}

/// Envuelve una fuente de audio para copiar sus muestras al osciloscopio.
///
/// La muestra original se devuelve intacta (`Some(sample)`), así que el sonido
/// que llega al dispositivo es exactamente el mismo que sin el tap.
pub struct SampleTap<I> {
    inner: I,
    shared: Arc<ScopeBuffer>,
    rate: u32,
    channels: u16,
    buf: Vec<f32>,
}

impl<I: Source<Item = i16>> SampleTap<I> {
    pub fn new(inner: I, shared: Arc<ScopeBuffer>) -> Self {
        let rate = inner.sample_rate();
        let channels = inner.channels().max(1);
        Self {
            inner,
            shared,
            rate,
            channels,
            buf: Vec::with_capacity(TAP_CHUNK),
        }
    }

    fn flush(&mut self) {
        if !self.buf.is_empty() {
            self.shared.push_block(&self.buf, self.rate, self.channels);
            self.buf.clear();
        }
    }
}

impl<I: Source<Item = i16>> Iterator for SampleTap<I> {
    type Item = i16;

    #[inline]
    fn next(&mut self) -> Option<i16> {
        let Some(sample) = self.inner.next() else {
            // Fin de pista: publica el resto (<1024 muestras) para no dejar
            // el último tramo fuera del osciloscopio.
            self.flush();
            return None;
        };
        self.buf.push(sample as f32 / 32768.0);
        if self.buf.len() >= TAP_CHUNK {
            self.flush();
        }
        Some(sample)
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        self.inner.size_hint()
    }
}

impl<I: Source<Item = i16>> Source for SampleTap<I> {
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
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        // Reenviar el seek es clave: si no, adelantar/retroceder deja de
        // funcionar al envolver la fuente con el tap.
        self.inner.try_seek(pos)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;

    fn tap_pcm(data: Vec<i16>, rate: u32, channels: u16, scope: &Arc<ScopeBuffer>) -> Vec<i16> {
        let source = SamplesBuffer::new(channels, rate, data.clone());
        let tap = SampleTap::new(source, scope.clone());
        let out: Vec<i16> = tap.collect();
        out
    }

    #[test]
    fn tap_forwards_samples_bit_exact_and_publishes_them() {
        let scope = ScopeBuffer::new_handle();
        let data: Vec<i16> = (0..3000i32)
            .map(|i| ((i * 37 % 30000) - 15000) as i16)
            .collect();
        let out = tap_pcm(data.clone(), 48_000, 1, &scope);
        assert_eq!(out, data, "el tap no debe alterar ni una muestra");

        let snap = scope.snapshot(4000);
        assert_eq!(snap.sample_rate, 48_000);
        assert_eq!(snap.channels, 1);
        assert_eq!(snap.samples.len(), data.len());
        let expected_peak = data
            .iter()
            .map(|s| (*s as f32 / 32768.0).abs())
            .fold(0.0f32, f32::max);
        assert!((snap.peak - expected_peak).abs() < 1e-6);
        assert!(snap.has_signal());
    }

    #[test]
    fn stereo_frames_are_mixed_to_mono_and_ring_keeps_the_latest() {
        let scope = ScopeBuffer::new_handle();
        // 160k muestras estéreo (> RING_CAPACITY) con L=+0.5, R=-0.5 fijos.
        let data: Vec<i16> = [16384i16, -16384]
            .into_iter()
            .cycle()
            .take(160_000)
            .collect();
        let _ = tap_pcm(data, 44_100, 2, &scope);
        let snap = scope.snapshot(100_000);
        assert_eq!(snap.channels, 2);
        assert!(snap.samples.len() <= RING_CAPACITY / 2 + 1);
        assert!(
            snap.samples.iter().all(|s| s.abs() < 1e-6),
            "L+R promedio = 0"
        );
    }

    #[test]
    fn trigger_aligns_sine_on_rising_zero_crossing() {
        let rate = 44_100u32;
        let freq = 100.0f32;
        let data: Vec<i16> = (0..4000)
            .map(|n| {
                let t = n as f32 / rate as f32;
                ((2.0 * std::f32::consts::PI * freq * t).sin() * 30_000.0) as i16
            })
            .collect();
        let scope = ScopeBuffer::new_handle();
        let _ = tap_pcm(data, rate, 1, &scope);
        let snap = scope.snapshot(4000);
        let frames = snap.frames_for_ms(WINDOW_MS);
        let win = snap.triggered(frames);
        assert_eq!(win.len(), frames);
        assert!(win[0] > 0.0, "el disparo empieza en flanco ascendente");
        let period = (rate as f32 / freq) as usize;
        assert!(win[0] < 0.08, "arranca cerca de cero: {}", win[0]);
        let p = snap.triggered(frames);
        assert_eq!(p.len(), frames);
        // Un periodo después de la ventana repetida el cruce debe ser coherente:
        // la muestra inicial de cada ventana consecutiva debe ser casi igual.
        let full = snap.triggered(frames * 2);
        if full.len() == frames * 2 {
            assert!((full[0] - full[period]).abs() < 0.05);
        }
    }

    #[test]
    fn envelope_keeps_peaks_and_levels_report_energy() {
        let env = envelope(&[-1.0, 1.0, 0.5, 0.5], 2);
        assert_eq!(env.len(), 2);
        assert_eq!(env[0], (-1.0, 1.0));
        assert!((env[1].1 - 0.5).abs() < 1e-6);

        let lv = levels(&[0.0, 0.0, 1.0, -1.0], 2);
        assert!((lv[0].0 - 0.0).abs() < 1e-6);
        assert!((lv[1].0 - 1.0).abs() < 1e-6);
        assert!((lv[1].1 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn dbfs_and_rate_labels() {
        assert!((dbfs(1.0).unwrap() - 0.0).abs() < 1e-4);
        assert!((dbfs(0.5).unwrap() + 6.0206).abs() < 1e-2);
        assert!(dbfs(0.0).is_none());
        assert_eq!(fmt_rate(44_100), "44.1 kHz");
        assert_eq!(fmt_rate(48_000), "48 kHz");
        assert_eq!(fmt_rate(96_000), "96 kHz");
    }

    #[test]
    fn empty_snapshot_is_safe() {
        let scope = ScopeBuffer::new();
        let snap = scope.snapshot(100);
        assert!(snap.samples.is_empty());
        assert!(!snap.has_signal());
        assert!(snap.triggered(100).is_empty());
    }
}
