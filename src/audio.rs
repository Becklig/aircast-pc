//! Capture de l'audio du système (partageur) et lecture (spectateur).
//!
//! Le protocole v3 transporte du PCM 16 bits petit-boutiste, stéréo,
//! 48 kHz, par paquets de 20 ms (960 trames, 3840 octets).
//!
//! - Sous Linux, la capture utilise `parec` (PulseAudio/PipeWire) avec repli
//!   sur `pw-record`, et la lecture `paplay` avec replis `pacat`, `pw-play`
//!   puis `aplay`.
//! - Sous Windows, la capture passe par la boucle WASAPI (WASAPI loopback)
//!   et la lecture par WASAPI en mode partagé.
//!
//! Les tests unitaires n'exécutent jamais de processus externe : ils
//! vérifient le découpage PCM et les conversions d'échantillons.

use crate::protocol::{
    AUDIO_BITS_PER_SAMPLE, AUDIO_CHANNELS, AUDIO_PACKET_BYTES, AUDIO_SAMPLE_RATE,
};
use std::collections::VecDeque;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

/// Nombre maximal de paquets en attente côté lecteur (environ 100 ms).
/// Au-delà, les paquets les plus anciens sont abandonnés pour borner la
/// latence au lieu de laisser le retard s'accumuler.
pub const MAX_PLAYBACK_QUEUE: usize = 5;

/// État lisible de la capture ou de la lecture audio.
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioStatus {
    Disabled,
    Starting,
    Active,
    Unavailable(String),
    Error(String),
}

impl Default for AudioStatus {
    fn default() -> Self {
        Self::Disabled
    }
}

#[allow(dead_code)]
impl AudioStatus {
    /// Libellé court pour l'interface.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Disabled => "Désactivé",
            Self::Starting => "Démarrage…",
            Self::Active => "Actif",
            Self::Unavailable(_) | Self::Error(_) => "Indisponible",
        }
    }

    /// Détail affichable (message d'erreur éventuel).
    pub fn detail(&self) -> Option<&str> {
        match self {
            Self::Unavailable(message) | Self::Error(message) => Some(message),
            _ => None,
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, Self::Active)
    }
}

fn set_status(slot: &Mutex<AudioStatus>, status: AudioStatus) {
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = status;
}

fn read_status(slot: &Mutex<AudioStatus>) -> AudioStatus {
    slot.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Découpe un flux d'octets en paquets PCM de taille fixe (20 ms).
#[derive(Debug, Default)]
pub struct PcmChunker {
    buffer: Vec<u8>,
}

impl PcmChunker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ajoute des octets et renvoie les paquets complets disponibles.
    pub fn push(&mut self, data: &[u8]) -> Vec<Vec<u8>> {
        self.buffer.extend_from_slice(data);
        let mut packets = Vec::new();
        while self.buffer.len() >= AUDIO_PACKET_BYTES {
            let rest = self.buffer.split_off(AUDIO_PACKET_BYTES);
            packets.push(std::mem::replace(&mut self.buffer, rest));
        }
        packets
    }

    /// Nombre d'octets en attente d'un paquet complet.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn pending(&self) -> usize {
        self.buffer.len()
    }
}

/// Description d'un format PCM entrelacé.
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PcmFormat {
    pub sample_rate: u32,
    pub channels: u16,
    pub bits: u16,
    pub is_float: bool,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl PcmFormat {
    pub fn bytes_per_sample(&self) -> usize {
        (self.bits as usize / 8).max(1)
    }

    pub fn frame_bytes(&self) -> usize {
        self.bytes_per_sample() * self.channels.max(1) as usize
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
pub const PROTOCOL_FORMAT: PcmFormat = PcmFormat {
    sample_rate: AUDIO_SAMPLE_RATE,
    channels: AUDIO_CHANNELS,
    bits: AUDIO_BITS_PER_SAMPLE,
    is_float: false,
};

#[cfg_attr(not(windows), allow(dead_code))]
fn decode_sample(bytes: &[u8], format: &PcmFormat) -> f32 {
    if format.is_float && format.bits == 32 && bytes.len() >= 4 {
        let value = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if value.is_finite() {
            return value.clamp(-1.0, 1.0);
        }
        return 0.0;
    }
    match format.bits {
        16 if bytes.len() >= 2 => i16::from_le_bytes([bytes[0], bytes[1]]) as f32 / 32_768.0,
        24 if bytes.len() >= 3 => {
            let value = i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]) >> 8;
            value as f32 / 8_388_608.0
        }
        32 if bytes.len() >= 4 => {
            i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f32 / 2_147_483_648.0
        }
        _ => 0.0,
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn encode_sample(sample: f32, format: &PcmFormat, out: &mut Vec<u8>) {
    let sample = sample.clamp(-1.0, 1.0);
    if format.is_float && format.bits == 32 {
        out.extend_from_slice(&sample.to_le_bytes());
        return;
    }
    match format.bits {
        24 => {
            let value = (sample * 8_388_608.0)
                .round()
                .clamp(-8_388_608.0, 8_388_607.0) as i32;
            out.extend_from_slice(&value.to_le_bytes()[..3]);
        }
        32 => {
            let value = (sample as f64 * 2_147_483_648.0)
                .round()
                .clamp(-2_147_483_648.0, 2_147_483_647.0) as i32;
            out.extend_from_slice(&value.to_le_bytes());
        }
        _ => {
            let value = (sample * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16;
            out.extend_from_slice(&value.to_le_bytes());
        }
    }
}

#[cfg_attr(not(windows), allow(dead_code))]
fn decode_stereo_frames(input: &[u8], format: &PcmFormat) -> Vec<[f32; 2]> {
    let channels = format.channels.max(1) as usize;
    let bps = format.bytes_per_sample();
    let frame_bytes = bps * channels;
    if frame_bytes == 0 {
        return Vec::new();
    }
    let frames = input.len() / frame_bytes;
    let mut stereo = Vec::with_capacity(frames);
    for index in 0..frames {
        let base = index * frame_bytes;
        let left = decode_sample(&input[base..base + bps], format);
        let right = if channels >= 2 {
            decode_sample(&input[base + bps..base + 2 * bps], format)
        } else {
            left
        };
        stereo.push([left, right]);
    }
    stereo
}

#[cfg_attr(not(windows), allow(dead_code))]
fn resample_stereo(input: &[[f32; 2]], source_rate: u32, target_rate: u32) -> Vec<[f32; 2]> {
    if input.is_empty() || source_rate == 0 || target_rate == 0 {
        return Vec::new();
    }
    if source_rate == target_rate {
        return input.to_vec();
    }
    let out_len = ((input.len() as u64 * target_rate as u64 + source_rate as u64 / 2)
        / source_rate as u64) as usize;
    let step = source_rate as f64 / target_rate as f64;
    let mut output = Vec::with_capacity(out_len);
    for index in 0..out_len {
        let position = index as f64 * step;
        let left_index = position.floor() as usize;
        let frac = (position - left_index as f64) as f32;
        let a = input[left_index.min(input.len() - 1)];
        let b = input[(left_index + 1).min(input.len() - 1)];
        output.push([a[0] + (b[0] - a[0]) * frac, a[1] + (b[1] - a[1]) * frac]);
    }
    output
}

#[cfg_attr(not(windows), allow(dead_code))]
fn encode_interleaved(stereo: &[[f32; 2]], format: &PcmFormat, out: &mut Vec<u8>) {
    let channels = format.channels.max(1) as usize;
    for &[left, right] in stereo {
        if channels == 1 {
            encode_sample((left + right) * 0.5, format, out);
        } else {
            encode_sample(left, format, out);
            encode_sample(right, format, out);
            for _ in 2..channels {
                encode_sample(0.0, format, out);
            }
        }
    }
}

/// Convertit un tampon PCM quelconque (format de mixage système) en PCM du
/// protocole (s16le, stéréo, 48 kHz).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn convert_to_protocol(input: &[u8], format: &PcmFormat) -> Vec<u8> {
    let stereo = decode_stereo_frames(input, format);
    let resampled = resample_stereo(&stereo, format.sample_rate, AUDIO_SAMPLE_RATE);
    let mut out = Vec::with_capacity(resampled.len() * 4);
    encode_interleaved(&resampled, &PROTOCOL_FORMAT, &mut out);
    out
}

/// Convertit du PCM du protocole (s16le, stéréo, 48 kHz) vers un format de
/// lecture système.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn convert_from_protocol(input: &[u8], format: &PcmFormat) -> Vec<u8> {
    let stereo = decode_stereo_frames(input, &PROTOCOL_FORMAT);
    let resampled = resample_stereo(&stereo, AUDIO_SAMPLE_RATE, format.sample_rate);
    let mut out = Vec::with_capacity(resampled.len() * format.frame_bytes());
    encode_interleaved(&resampled, format, &mut out);
    out
}

/// Handle de la capture audio du partageur.
pub struct AudioCaptureHandle {
    stop: Arc<AtomicBool>,
    status: Arc<Mutex<AudioStatus>>,
    thread: Option<JoinHandle<()>>,
    child: Arc<Mutex<Option<Child>>>,
}

impl AudioCaptureHandle {
    pub fn status(&self) -> AudioStatus {
        read_status(&self.status)
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for AudioCaptureHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Démarre la capture de l'audio système. `on_packet` reçoit des paquets PCM
/// de [`AUDIO_PACKET_BYTES`] octets prêts à être envoyés.
pub fn spawn_capture<F>(on_packet: F) -> AudioCaptureHandle
where
    F: Fn(Vec<u8>) + Send + 'static,
{
    let stop = Arc::new(AtomicBool::new(false));
    let status = Arc::new(Mutex::new(AudioStatus::Starting));
    let child = Arc::new(Mutex::new(None::<Child>));

    let stop_thread = stop.clone();
    let status_thread = status.clone();
    let child_thread = child.clone();
    let thread = thread::Builder::new()
        .name("aircast-audio-capture".to_string())
        .spawn(move || {
            let _ = &child_thread;
            #[cfg(target_os = "linux")]
            {
                let result =
                    run_linux_capture(&stop_thread, &status_thread, &child_thread, &on_packet);
                if let Err(message) = result {
                    if !stop_thread.load(Ordering::Relaxed) {
                        set_status(&status_thread, AudioStatus::Error(message));
                    }
                }
            }
            #[cfg(windows)]
            {
                let result = unsafe {
                    windows_audio::run_windows_capture(&stop_thread, &status_thread, &on_packet)
                };
                if let Err(message) = result {
                    if !stop_thread.load(Ordering::Relaxed) {
                        set_status(&status_thread, AudioStatus::Error(message));
                    }
                }
            }
            #[cfg(not(any(target_os = "linux", windows)))]
            {
                let _ = (&on_packet, &child_thread);
                set_status(
                    &status_thread,
                    AudioStatus::Unavailable(
                        "La capture audio n'est pas prise en charge sur ce système.".to_string(),
                    ),
                );
            }
        })
        .expect("impossible de démarrer la capture audio");

    AudioCaptureHandle {
        stop,
        status,
        thread: Some(thread),
        child,
    }
}

#[cfg(target_os = "linux")]
fn spawn_linux_capture() -> Result<Child, String> {
    use std::process::{Command, Stdio};

    let candidates: [(&str, &[&str]); 2] = [
        (
            "parec",
            &[
                "--device=@DEFAULT_MONITOR@",
                "--format=s16le",
                "--rate=48000",
                "--channels=2",
                "--latency-msec=20",
            ],
        ),
        (
            "pw-record",
            &[
                "--format=s16",
                "--rate=48000",
                "--channels=2",
                "--latency=20ms",
                "--target=@DEFAULT_MONITOR@",
                "-",
            ],
        ),
    ];
    let mut errors = Vec::new();
    for (program, args) in candidates {
        match Command::new(program)
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                errors.push(format!("{program} introuvable"));
            }
            Err(error) => errors.push(format!("{program} : {error}")),
        }
    }
    Err(format!(
        "Aucun outil de capture audio disponible (parec ou pw-record) : {}",
        errors.join(" ; ")
    ))
}

#[cfg(target_os = "linux")]
fn run_linux_capture<F>(
    stop: &AtomicBool,
    status: &Mutex<AudioStatus>,
    child_slot: &Mutex<Option<Child>>,
    on_packet: &F,
) -> Result<(), String>
where
    F: Fn(Vec<u8>),
{
    use std::io::Read;

    let mut child = spawn_linux_capture()?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Flux de capture audio indisponible.".to_string())?;
    *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    if stop.load(Ordering::Relaxed) {
        return Ok(());
    }
    set_status(status, AudioStatus::Active);

    let mut chunker = PcmChunker::new();
    let mut buffer = [0u8; 8192];
    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        match stdout.read(&mut buffer) {
            Ok(0) => {
                if !stop.load(Ordering::Relaxed) {
                    return Err(
                        "La capture audio du système s'est arrêtée de manière inattendue."
                            .to_string(),
                    );
                }
                break;
            }
            Ok(read) => {
                for packet in chunker.push(&buffer[..read]) {
                    if stop.load(Ordering::Relaxed) {
                        break;
                    }
                    on_packet(packet);
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                return Err(format!("Erreur de capture audio : {error}"));
            }
        }
    }

    let child = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    Ok(())
}

struct PlaybackState {
    queue: VecDeque<Vec<u8>>,
    stop: bool,
}

fn enqueue_playback_packet(queue: &mut VecDeque<Vec<u8>>, packet: Vec<u8>, max: usize) {
    while queue.len() >= max {
        queue.pop_front();
    }
    queue.push_back(packet);
}

/// Lecteur audio du spectateur. Le processus ou le flux de lecture n'est
/// démarré qu'au premier paquet reçu.
pub struct AudioPlayer {
    state: Arc<(Mutex<PlaybackState>, Condvar)>,
    status: Arc<Mutex<AudioStatus>>,
    child: Arc<Mutex<Option<Child>>>,
    thread: Option<JoinHandle<()>>,
}

impl AudioPlayer {
    pub fn new() -> Self {
        let state = Arc::new((
            Mutex::new(PlaybackState {
                queue: VecDeque::new(),
                stop: false,
            }),
            Condvar::new(),
        ));
        let status = Arc::new(Mutex::new(AudioStatus::Starting));
        let child = Arc::new(Mutex::new(None::<Child>));

        let state_thread = state.clone();
        let status_thread = status.clone();
        let child_thread = child.clone();
        let thread = thread::Builder::new()
            .name("aircast-audio-playback".to_string())
            .spawn(move || {
                run_playback_thread(state_thread, status_thread, child_thread);
            })
            .expect("impossible de démarrer la lecture audio");

        Self {
            state,
            status,
            child,
            thread: Some(thread),
        }
    }

    /// Ajoute un paquet PCM à lire. Ne bloque jamais l'appelant.
    pub fn push(&self, packet: &[u8]) {
        if packet.is_empty() {
            return;
        }
        let (lock, condvar) = &*self.state;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        if guard.stop {
            return;
        }
        enqueue_playback_packet(&mut guard.queue, packet.to_vec(), MAX_PLAYBACK_QUEUE);
        condvar.notify_one();
    }

    pub fn status(&self) -> AudioStatus {
        read_status(&self.status)
    }

    pub fn error(&self) -> Option<String> {
        match self.status() {
            AudioStatus::Error(message) | AudioStatus::Unavailable(message) => Some(message),
            _ => None,
        }
    }

    pub fn stop(&mut self) {
        {
            let (lock, condvar) = &*self.state;
            let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
            guard.stop = true;
            condvar.notify_all();
        }
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Default for AudioPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_playback_thread(
    state: Arc<(Mutex<PlaybackState>, Condvar)>,
    status: Arc<Mutex<AudioStatus>>,
    child_slot: Arc<Mutex<Option<Child>>>,
) {
    let _ = &child_slot;
    let first = {
        let (lock, condvar) = &*state;
        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if guard.stop {
                return;
            }
            if let Some(packet) = guard.queue.pop_front() {
                break Some(packet);
            }
            guard = condvar.wait(guard).unwrap_or_else(|e| e.into_inner());
        }
    };
    let Some(first) = first else {
        return;
    };

    #[cfg(test)]
    {
        let _ = first;
        run_test_sink(&state, &status);
    }

    #[cfg(all(not(test), target_os = "linux"))]
    {
        match run_linux_playback(&state, &status, &child_slot, first) {
            Ok(()) => {}
            Err(message) => {
                if !playback_stopped(&state) {
                    set_status(&status, AudioStatus::Error(message));
                }
            }
        }
    }

    #[cfg(all(not(test), windows))]
    {
        match unsafe { windows_audio::run_windows_playback(&state, &status, &child_slot, first) } {
            Ok(()) => {}
            Err(message) => {
                if !playback_stopped(&state) {
                    set_status(&status, AudioStatus::Error(message));
                }
            }
        }
    }

    #[cfg(all(not(test), not(any(target_os = "linux", windows))))]
    {
        let _ = first;
        set_status(
            &status,
            AudioStatus::Unavailable(
                "La lecture audio n'est pas prise en charge sur ce système.".to_string(),
            ),
        );
    }
}

#[cfg(not(test))]
fn playback_stopped(state: &Arc<(Mutex<PlaybackState>, Condvar)>) -> bool {
    let (lock, _) = &**state;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    guard.stop
}

#[cfg(test)]
fn run_test_sink(state: &Arc<(Mutex<PlaybackState>, Condvar)>, status: &Mutex<AudioStatus>) {
    set_status(status, AudioStatus::Active);
    let (lock, condvar) = &**state;
    let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        guard.queue.clear();
        if guard.stop {
            return;
        }
        guard = condvar
            .wait_timeout(guard, std::time::Duration::from_millis(20))
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
}

#[cfg(all(not(test), target_os = "linux"))]
fn spawn_linux_player() -> Result<Child, String> {
    use std::process::{Command, Stdio};

    let candidates: [(&str, &[&str]); 4] = [
        (
            "paplay",
            &[
                "--raw",
                "--format=s16le",
                "--rate=48000",
                "--channels=2",
                "--latency-msec=40",
            ],
        ),
        (
            "pacat",
            &[
                "--playback",
                "--raw",
                "--format=s16le",
                "--rate=48000",
                "--channels=2",
                "--latency-msec=40",
            ],
        ),
        (
            "pw-play",
            &[
                "--format=s16",
                "--rate=48000",
                "--channels=2",
                "--latency=40ms",
                "-",
            ],
        ),
        (
            "aplay",
            &["-t", "raw", "-f", "S16_LE", "-r", "48000", "-c", "2", "-q"],
        ),
    ];
    let mut errors = Vec::new();
    for (program, args) in candidates {
        match Command::new(program)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => return Ok(child),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                errors.push(format!("{program} introuvable"));
            }
            Err(error) => errors.push(format!("{program} : {error}")),
        }
    }
    Err(format!(
        "Aucun outil de lecture audio disponible (paplay, pacat, pw-play ou aplay) : {}",
        errors.join(" ; ")
    ))
}

#[cfg(all(not(test), target_os = "linux"))]
fn run_linux_playback(
    state: &Arc<(Mutex<PlaybackState>, Condvar)>,
    status: &Mutex<AudioStatus>,
    child_slot: &Mutex<Option<Child>>,
    first: Vec<u8>,
) -> Result<(), String> {
    use std::io::Write;

    let mut child = spawn_linux_player()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Entrée audio du lecteur indisponible.".to_string())?;
    *child_slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(child);
    set_status(status, AudioStatus::Active);

    let mut result = Ok(());
    let mut write_packet = |packet: &[u8]| -> Result<(), String> {
        stdin
            .write_all(packet)
            .and_then(|_| stdin.flush())
            .map_err(|error| format!("Lecture audio interrompue : {error}"))
    };

    if let Err(error) = write_packet(&first) {
        if !playback_stopped(state) {
            result = Err(error);
        }
    } else {
        loop {
            let packet = {
                let (lock, condvar) = &**state;
                let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                loop {
                    if guard.stop {
                        break None;
                    }
                    if let Some(packet) = guard.queue.pop_front() {
                        break Some(packet);
                    }
                    guard = condvar
                        .wait_timeout(guard, std::time::Duration::from_millis(100))
                        .unwrap_or_else(|e| e.into_inner())
                        .0;
                }
            };
            let Some(packet) = packet else {
                break;
            };
            if let Err(error) = write_packet(&packet) {
                if !playback_stopped(state) {
                    result = Err(error);
                }
                break;
            }
        }
    }

    let child = child_slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut child) = child {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(windows)]
mod windows_audio {
    use super::*;
    use std::ffi::c_void;
    use std::ptr;
    #[cfg(not(test))]
    use windows::Win32::Media::Audio::IAudioRenderClient;
    use windows::Win32::Media::Audio::{
        eConsole, eRender, IAudioCaptureClient, IAudioClient, IMMDeviceEnumerator,
        MMDeviceEnumerator, AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_SHAREMODE_SHARED,
        AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_MULTITHREADED,
    };

    const WAVE_FORMAT_EXTENSIBLE: u16 = 0xFFFE;
    #[cfg(not(test))]
    const BUFFER_DURATION_100NS: i64 = 600_000; // 60 ms
    const LOOPBACK_DURATION_100NS: i64 = 600_000; // 60 ms

    fn mix_format_details(pointer: *const WAVEFORMATEX) -> (WAVEFORMATEX, bool) {
        let format = unsafe { ptr::read_unaligned(pointer) };
        let mut is_float = format.wFormatTag == 3;
        if format.wFormatTag == WAVE_FORMAT_EXTENSIBLE {
            let extensible = unsafe { ptr::read_unaligned(pointer as *const WAVEFORMATEXTENSIBLE) };
            let _ = extensible;
            // Data1 du GUID SubFormat : 3 = IEEE float, 1 = PCM.
            let subformat =
                unsafe { ptr::read_unaligned((pointer as *const u8).add(24) as *const u32) };
            is_float = subformat == 3;
        }
        (format, is_float)
    }

    fn format_of(format: &WAVEFORMATEX, is_float: bool) -> PcmFormat {
        PcmFormat {
            sample_rate: format.nSamplesPerSec,
            channels: format.nChannels,
            bits: format.wBitsPerSample,
            is_float,
        }
    }

    pub unsafe fn run_windows_capture<F>(
        stop: &AtomicBool,
        status: &Mutex<AudioStatus>,
        on_packet: &F,
    ) -> Result<(), String>
    where
        F: Fn(Vec<u8>),
    {
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = init.is_ok();
        let result = (|| -> Result<(), String> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|error| format!("Audio Windows indisponible : {}", error.message()))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|error| {
                    format!("Périphérique de sortie introuvable : {}", error.message())
                })?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|error| {
                format!("Initialisation WASAPI impossible : {}", error.message())
            })?;
            let mix_pointer = client
                .GetMixFormat()
                .map_err(|error| format!("Format audio système illisible : {}", error.message()))?;
            let (mix, is_float) = mix_format_details(mix_pointer);
            let format = format_of(&mix, is_float);
            let init_result = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                LOOPBACK_DURATION_100NS,
                0,
                mix_pointer,
                None,
            );
            CoTaskMemFree(Some(mix_pointer as *const c_void));
            init_result.map_err(|error| {
                format!("Capture audio WASAPI impossible : {}", error.message())
            })?;
            let capture: IAudioCaptureClient = client.GetService().map_err(|error| {
                format!(
                    "Service de capture WASAPI indisponible : {}",
                    error.message()
                )
            })?;
            client.Start().map_err(|error| {
                format!(
                    "Démarrage de la capture audio impossible : {}",
                    error.message()
                )
            })?;
            set_status(status, AudioStatus::Active);

            let mut chunker = PcmChunker::new();
            let frame_bytes = format.frame_bytes().max(1);
            while !stop.load(Ordering::Relaxed) {
                let mut packet_frames = capture.GetNextPacketSize().map_err(|error| {
                    format!("Lecture audio WASAPI interrompue : {}", error.message())
                })?;
                while packet_frames > 0 {
                    let mut data: *mut u8 = ptr::null_mut();
                    let mut frames: u32 = 0;
                    let mut flags: u32 = 0;
                    capture
                        .GetBuffer(&mut data, &mut frames, &mut flags, None, None)
                        .map_err(|error| {
                            format!("Lecture audio WASAPI interrompue : {}", error.message())
                        })?;
                    let mut silence_bytes = Vec::new();
                    let slice: &[u8] = if frames == 0 {
                        &[]
                    } else if flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32) != 0 || data.is_null() {
                        silence_bytes.resize(frames as usize * frame_bytes, 0);
                        &silence_bytes
                    } else {
                        std::slice::from_raw_parts(data, frames as usize * frame_bytes)
                    };
                    if !slice.is_empty() {
                        let converted = convert_to_protocol(slice, &format);
                        for packet in chunker.push(&converted) {
                            if stop.load(Ordering::Relaxed) {
                                break;
                            }
                            on_packet(packet);
                        }
                    }
                    capture.ReleaseBuffer(frames).map_err(|error| {
                        format!("Lecture audio WASAPI interrompue : {}", error.message())
                    })?;
                    packet_frames = capture.GetNextPacketSize().map_err(|error| {
                        format!("Lecture audio WASAPI interrompue : {}", error.message())
                    })?;
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = client.Stop();
            Ok(())
        })();
        if should_uninit {
            CoUninitialize();
        }
        result
    }

    #[cfg(not(test))]
    pub unsafe fn run_windows_playback(
        state: &Arc<(Mutex<PlaybackState>, Condvar)>,
        status: &Mutex<AudioStatus>,
        child_slot: &Mutex<Option<Child>>,
        first: Vec<u8>,
    ) -> Result<(), String> {
        let _ = child_slot;
        let init = CoInitializeEx(None, COINIT_MULTITHREADED);
        let should_uninit = init.is_ok();
        let result = (|| -> Result<(), String> {
            let enumerator: IMMDeviceEnumerator =
                CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .map_err(|error| format!("Audio Windows indisponible : {}", error.message()))?;
            let device = enumerator
                .GetDefaultAudioEndpoint(eRender, eConsole)
                .map_err(|error| {
                    format!("Périphérique de sortie introuvable : {}", error.message())
                })?;
            let client: IAudioClient = device.Activate(CLSCTX_ALL, None).map_err(|error| {
                format!("Initialisation WASAPI impossible : {}", error.message())
            })?;
            let mix_pointer = client
                .GetMixFormat()
                .map_err(|error| format!("Format audio système illisible : {}", error.message()))?;
            let (mix, is_float) = mix_format_details(mix_pointer);
            let format = format_of(&mix, is_float);
            let init_result = client.Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                0,
                BUFFER_DURATION_100NS,
                0,
                mix_pointer,
                None,
            );
            CoTaskMemFree(Some(mix_pointer as *const c_void));
            init_result.map_err(|error| {
                format!("Lecture audio WASAPI impossible : {}", error.message())
            })?;
            let buffer_frames = client
                .GetBufferSize()
                .map_err(|error| format!("Tampon audio WASAPI illisible : {}", error.message()))?;
            let render: IAudioRenderClient = client.GetService().map_err(|error| {
                format!(
                    "Service de lecture WASAPI indisponible : {}",
                    error.message()
                )
            })?;
            client.Start().map_err(|error| {
                format!(
                    "Démarrage de la lecture audio impossible : {}",
                    error.message()
                )
            })?;
            set_status(status, AudioStatus::Active);

            let frame_bytes = format.frame_bytes().max(1);
            let mut pending = convert_from_protocol(&first, &format);
            loop {
                if playback_stopped(state) {
                    break;
                }
                if pending.is_empty() {
                    let next = {
                        let (lock, condvar) = &**state;
                        let mut guard = lock.lock().unwrap_or_else(|e| e.into_inner());
                        if guard.stop {
                            break;
                        }
                        match guard.queue.pop_front() {
                            Some(packet) => Some(packet),
                            None => {
                                let waited = condvar
                                    .wait_timeout(guard, std::time::Duration::from_millis(10))
                                    .unwrap_or_else(|e| e.into_inner());
                                drop(waited);
                                None
                            }
                        }
                    };
                    if let Some(packet) = next {
                        pending = convert_from_protocol(&packet, &format);
                    }
                }
                let padding = client.GetCurrentPadding().unwrap_or(0);
                let available = buffer_frames.saturating_sub(padding) as usize;
                if !pending.is_empty() && available > 0 {
                    let frames_to_write = (pending.len() / frame_bytes).min(available);
                    if frames_to_write > 0 {
                        let destination =
                            render.GetBuffer(frames_to_write as u32).map_err(|error| {
                                format!("Lecture audio WASAPI impossible : {}", error.message())
                            })?;
                        let count = frames_to_write * frame_bytes;
                        ptr::copy_nonoverlapping(pending.as_ptr(), destination, count);
                        render
                            .ReleaseBuffer(frames_to_write as u32, 0)
                            .map_err(|error| {
                                format!("Lecture audio WASAPI impossible : {}", error.message())
                            })?;
                        pending.drain(..count);
                    }
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
            let _ = client.Stop();
            Ok(())
        })();
        if should_uninit {
            CoUninitialize();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunker_splits_stream_into_20ms_packets() {
        let mut chunker = PcmChunker::new();
        let data = vec![7u8; AUDIO_PACKET_BYTES * 2 + 123];
        let packets = chunker.push(&data);
        assert_eq!(packets.len(), 2);
        assert!(packets.iter().all(|p| p.len() == AUDIO_PACKET_BYTES));
        assert_eq!(chunker.pending(), 123);
        assert_eq!(packets[0][0], 7);
        assert_eq!(packets[1][AUDIO_PACKET_BYTES - 1], 7);

        let rest = chunker.push(&vec![3u8; AUDIO_PACKET_BYTES - 123]);
        assert_eq!(rest.len(), 1);
        assert_eq!(rest[0].len(), AUDIO_PACKET_BYTES);
        assert_eq!(chunker.pending(), 0);
        assert_eq!(AUDIO_PACKET_BYTES, 3840);
    }

    #[test]
    fn conversion_preserves_stereo_48k_pcm() {
        let samples: Vec<i16> = vec![0, 1000, -1000, 32767, -32768, 12];
        let mut bytes = Vec::new();
        for sample in &samples {
            bytes.extend_from_slice(&sample.to_le_bytes());
        }
        let converted = convert_to_protocol(&bytes, &PROTOCOL_FORMAT);
        assert_eq!(converted, bytes);
        let roundtrip = convert_from_protocol(&converted, &PROTOCOL_FORMAT);
        assert_eq!(roundtrip, bytes);
    }

    #[test]
    fn conversion_handles_float_and_mono_and_resampling() {
        // 24 kHz mono flottant : chaque trame produit deux trames stéréo 48 kHz.
        let mut input = Vec::new();
        for value in [0.0f32, 0.5, -0.5, 1.0] {
            input.extend_from_slice(&value.to_le_bytes());
        }
        let format = PcmFormat {
            sample_rate: 24_000,
            channels: 1,
            bits: 32,
            is_float: true,
        };
        let converted = convert_to_protocol(&input, &format);
        assert_eq!(converted.len(), 8 * 4);
        let first = i16::from_le_bytes([converted[0], converted[1]]);
        let second = i16::from_le_bytes([converted[4], converted[5]]);
        assert_eq!(first, 0);
        assert!(second > 7_500 && second < 9_000);
        // Les deux canaux sont identiques pour une source mono.
        assert_eq!(&converted[0..2], &converted[2..4]);

        // Conversion vers un format de lecture flottant stéréo.
        let out_format = PcmFormat {
            sample_rate: 48_000,
            channels: 2,
            bits: 32,
            is_float: true,
        };
        let protocol = vec![0u8; AUDIO_PACKET_BYTES];
        let out = convert_from_protocol(&protocol, &out_format);
        assert_eq!(out.len(), 960 * 2 * 4);
    }

    #[test]
    fn test_player_drains_without_spawning_processes() {
        let player = AudioPlayer::new();
        for _ in 0..3 {
            player.push(&vec![1u8; AUDIO_PACKET_BYTES]);
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline && !player.status().is_active() {
            thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(player.status(), AudioStatus::Active);
        assert_eq!(player.error(), None);
    }

    #[test]
    fn playback_queue_keeps_only_recent_packets() {
        let mut queue = VecDeque::new();
        for seq in 0..20u8 {
            enqueue_playback_packet(&mut queue, vec![seq], MAX_PLAYBACK_QUEUE);
        }
        assert_eq!(MAX_PLAYBACK_QUEUE, 5);
        assert_eq!(queue.len(), MAX_PLAYBACK_QUEUE);
        assert_eq!(queue.front().unwrap()[0], 15);
        assert_eq!(queue.back().unwrap()[0], 19);
    }

    #[test]
    fn status_labels_are_french() {
        assert_eq!(AudioStatus::Disabled.label(), "Désactivé");
        assert_eq!(AudioStatus::Active.label(), "Actif");
        assert_eq!(AudioStatus::Starting.label(), "Démarrage…");
        assert_eq!(AudioStatus::Error("panne".into()).detail(), Some("panne"));
        assert_eq!(
            AudioStatus::Unavailable("non".into()).label(),
            "Indisponible"
        );
    }
}
