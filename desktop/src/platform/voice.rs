//! Recording and playing sound for the desktop program ([`crate::ui::Voice`]).
//!
//! One thread holds the microphone and the player and looks after them a few times a second while
//! either is in use; otherwise it sleeps. Windows records with its own wave input and plays with
//! MCI. Elsewhere the programs that come with the sound system do both, as the file dialog and the
//! clipboard already do: nothing is linked to a sound library. A recording is only ever in memory.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use iced::futures::channel::mpsc;
use iced::futures::stream::BoxStream;

use crate::ui::{Voice, VoiceEvent};

#[cfg(windows)]
use self::windows::{Player, Recorder};
#[cfg(not(windows))]
use self::programs::{Player, Recorder};

/// What speech is recorded at: enough for any recogniser, and small.
const RATE: u32 = 16_000;
const POLL: Duration = Duration::from_millis(40);

enum Ask {
    Record(u64),
    Finish,
    Cancel,
    Play(u64, String, Vec<u8>),
    Silence,
}

struct Desktop {
    ask: Sender<Ask>,
    events: Mutex<Option<mpsc::UnboundedReceiver<VoiceEvent>>>,
}

impl std::fmt::Debug for Desktop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Desktop")
    }
}

/// `None` when its thread cannot be started.
pub fn voice() -> Option<Arc<dyn Voice>> {
    let (ask, asked) = channel();
    let (say, events) = mpsc::unbounded();
    std::thread::Builder::new().name("voice".into()).spawn(move || attend(&asked, &say)).ok()?;
    Some(Arc::new(Desktop { ask, events: Mutex::new(Some(events)) }))
}

impl Voice for Desktop {
    fn record(&self, id: u64) {
        let _ = self.ask.send(Ask::Record(id));
    }

    fn finish(&self) {
        let _ = self.ask.send(Ask::Finish);
    }

    fn cancel(&self) {
        let _ = self.ask.send(Ask::Cancel);
    }

    fn play(&self, id: u64, mime: String, sound: Vec<u8>) {
        let _ = self.ask.send(Ask::Play(id, mime, sound));
    }

    fn silence(&self) {
        let _ = self.ask.send(Ask::Silence);
    }

    fn events(&self) -> BoxStream<'static, VoiceEvent> {
        match self.events.lock().ok().and_then(|mut events| events.take()) {
            Some(events) => Box::pin(events),
            None => Box::pin(iced::futures::stream::pending()),
        }
    }
}

/// The voice thread, until the program ends.
fn attend(asked: &Receiver<Ask>, say: &mpsc::UnboundedSender<VoiceEvent>) {
    let tell = |event| {
        let _ = say.unbounded_send(event);
    };
    // With whether the start of the recording was told.
    let mut recording: Option<(u64, Recorder, bool)> = None;
    let mut playing: Option<(u64, Player)> = None;
    loop {
        let ask = if recording.is_none() && playing.is_none() {
            match asked.recv() {
                Ok(ask) => Some(ask),
                Err(_) => return,
            }
        } else {
            match asked.recv_timeout(POLL) {
                Ok(ask) => Some(ask),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        };
        match ask {
            Some(Ask::Record(id)) => {
                // The one before lets go of the microphone first.
                recording = None;
                match Recorder::start() {
                    Ok(recorder) => recording = Some((id, recorder, false)),
                    Err(reason) => tell(VoiceEvent::Failed { id, reason }),
                }
            }
            Some(Ask::Finish) => {
                if let Some((id, recorder, _)) = recording.take() {
                    let samples = recorder.finish();
                    tell(if samples.is_empty() {
                        VoiceEvent::Failed { id, reason: "録音できませんでした".into() }
                    } else {
                        VoiceEvent::Recorded { id, mime: "audio/wav".into(), sound: wav(&samples) }
                    });
                }
            }
            Some(Ask::Cancel) => recording = None,
            Some(Ask::Play(id, mime, sound)) => {
                playing = None;
                match SoundFile::new(&mime, &sound).and_then(|file| Player::start(&mime, file)) {
                    Ok(player) => playing = Some((id, player)),
                    Err(reason) => tell(VoiceEvent::Failed { id, reason }),
                }
            }
            Some(Ask::Silence) => playing = None,
            None => {}
        }
        if let Some((id, recorder, told)) = &mut recording {
            let id = *id;
            match recorder.poll() {
                Ok(on) if on && !*told => {
                    *told = true;
                    tell(VoiceEvent::Started { id });
                }
                Ok(_) => {}
                Err(reason) => {
                    recording = None;
                    tell(VoiceEvent::Failed { id, reason });
                }
            }
        }
        if let Some((id, player)) = &mut playing {
            let id = *id;
            match player.poll() {
                Ok(false) => {}
                Ok(true) => {
                    playing = None;
                    tell(VoiceEvent::Played { id });
                }
                Err(reason) => {
                    playing = None;
                    tell(VoiceEvent::Failed { id, reason });
                }
            }
        }
    }
}

/// 16-bit mono samples as a WAV file.
fn wav(samples: &[u8]) -> Vec<u8> {
    let length = samples.len() as u32;
    let mut out = Vec::with_capacity(samples.len() + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + length).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&length.to_le_bytes());
    out.extend_from_slice(samples);
    out
}

/// A sound written where only this user reads it, for as long as it plays.
struct SoundFile(PathBuf);

impl SoundFile {
    fn new(mime: &str, sound: &[u8]) -> Result<Self, String> {
        let failed = |e: std::io::Error| format!("音声を書き出せませんでした（{}）", e.kind());
        let dir = std::env::temp_dir().join(format!("hermes-media-{}", std::process::id()));
        super::create_dir(&dir).map_err(failed)?;
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let file = Self(dir.join(format!("{at}.{}", extension(mime))));
        super::write_private(&file.0, sound).map_err(failed)?;
        Ok(file)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for SoundFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn extension(mime: &str) -> &'static str {
    match mime.split(';').next().unwrap_or_default().trim() {
        "audio/wav" | "audio/x-wav" | "audio/wave" => "wav",
        "audio/ogg" | "audio/opus" => "ogg",
        "audio/flac" | "audio/x-flac" => "flac",
        "audio/mp4" | "audio/aac" | "audio/m4a" => "m4a",
        _ => "mp3",
    }
}

#[cfg(windows)]
mod windows {
    use std::ptr::{null_mut, read_volatile};

    use windows_sys::Win32::Media::Audio::{
        CALLBACK_NULL, HWAVEIN, WAVE_FORMAT_PCM, WAVE_MAPPER, WAVEFORMATEX, WAVEHDR, WHDR_DONE, waveInAddBuffer, waveInClose, waveInOpen,
        waveInPrepareHeader, waveInReset, waveInStart, waveInUnprepareHeader,
    };
    use windows_sys::Win32::Media::Multimedia::{mciGetErrorStringW, mciSendStringW};

    use super::{RATE, SoundFile};

    /// A tenth of a second each: what is read late by less than all of them is not lost.
    const BUFFERS: usize = 12;
    const BUFFER_BYTES: usize = RATE as usize / 10 * 2;
    const HEADER: u32 = size_of::<WAVEHDR>() as u32;

    /// One buffer the system writes to. Boxed: the system holds its address.
    struct Buffer {
        header: WAVEHDR,
        data: [u8; BUFFER_BYTES],
    }

    pub struct Recorder {
        input: HWAVEIN,
        buffers: Vec<*mut Buffer>,
        /// The buffer filled next.
        next: usize,
        samples: Vec<u8>,
    }

    pub(super) fn format() -> WAVEFORMATEX {
        WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_PCM as u16,
            nChannels: 1,
            nSamplesPerSec: RATE,
            nAvgBytesPerSec: RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: 0,
        }
    }

    impl Recorder {
        pub fn start() -> Result<Self, String> {
            let mut input: HWAVEIN = null_mut();
            // SAFETY: `input` and the format live through the call; no callback is given.
            let opened = unsafe { waveInOpen(&mut input, WAVE_MAPPER, &format(), 0, 0, CALLBACK_NULL) };
            if opened != 0 {
                return Err("マイクを使えません。接続と、Windows の設定のマイクの許可を確認してください".into());
            }
            let mut recorder = Self { input, buffers: Vec::new(), next: 0, samples: Vec::new() };
            let mut ready = true;
            for _ in 0..BUFFERS {
                let buffer = Box::into_raw(Box::new(Buffer { header: WAVEHDR::default(), data: [0; BUFFER_BYTES] }));
                recorder.buffers.push(buffer);
                // SAFETY: the buffer was just allocated, and is freed only after the input let go
                // of it (see `drop`).
                ready &= unsafe {
                    (*buffer).header.lpData = (&raw mut (*buffer).data).cast();
                    (*buffer).header.dwBufferLength = BUFFER_BYTES as u32;
                    let header = &raw mut (*buffer).header;
                    waveInPrepareHeader(input, header, HEADER) == 0 && waveInAddBuffer(input, header, HEADER) == 0
                };
            }
            // SAFETY: the input is open.
            if !ready || unsafe { waveInStart(input) } != 0 {
                return Err("録音を始められませんでした".into());
            }
            Ok(recorder)
        }

        /// Takes what was recorded since; whether anything was yet.
        pub fn poll(&mut self) -> Result<bool, String> {
            for _ in 0..BUFFERS {
                if !self.take() {
                    break;
                }
                let header = self.header();
                // SAFETY: the system is done with this buffer, which stays prepared.
                let again = unsafe {
                    (*header).dwBytesRecorded = 0;
                    waveInAddBuffer(self.input, header, HEADER)
                };
                // As when the microphone was unplugged.
                if again != 0 {
                    return Err("録音が中断されました".into());
                }
                self.next = (self.next + 1) % BUFFERS;
            }
            Ok(!self.samples.is_empty())
        }

        pub fn finish(mut self) -> Vec<u8> {
            // SAFETY: the input is open; this gives back every buffer, the one being filled too.
            unsafe { waveInReset(self.input) };
            for _ in 0..BUFFERS {
                if !self.take() {
                    break;
                }
                self.next = (self.next + 1) % BUFFERS;
            }
            std::mem::take(&mut self.samples)
        }

        fn header(&self) -> *mut WAVEHDR {
            let buffer = self.buffers[self.next];
            // SAFETY: only the field's address is made, of a buffer that is still allocated.
            unsafe { &raw mut (*buffer).header }
        }

        /// Copies the next buffer if the system is done with it.
        fn take(&mut self) -> bool {
            let header = self.header();
            // SAFETY: the system writes these fields from its own thread, so they are read each
            // time; it does not write to the data once the buffer is done.
            unsafe {
                if read_volatile(&raw const (*header).dwFlags) & WHDR_DONE == 0 {
                    return false;
                }
                let count = (read_volatile(&raw const (*header).dwBytesRecorded) as usize).min(BUFFER_BYTES);
                let data = std::slice::from_raw_parts((&raw const (*self.buffers[self.next]).data).cast::<u8>(), count);
                self.samples.extend_from_slice(data);
            }
            true
        }
    }

    impl Drop for Recorder {
        fn drop(&mut self) {
            // SAFETY: after the reset the system holds none of the buffers, so each can be
            // unprepared and freed, and the input closed.
            unsafe {
                waveInReset(self.input);
                for buffer in self.buffers.drain(..) {
                    waveInUnprepareHeader(self.input, &raw mut (*buffer).header, HEADER);
                    drop(Box::from_raw(buffer));
                }
                waveInClose(self.input);
            }
        }
    }

    /// Sends one MCI command. They all come from the voice thread, which the devices belong to.
    fn mci(command: &str) -> Result<String, String> {
        let command: Vec<u16> = command.encode_utf16().chain([0]).collect();
        let mut said = [0u16; 256];
        // SAFETY: a command ending in zero, and room for the answer with its length.
        let error = unsafe { mciSendStringW(command.as_ptr(), said.as_mut_ptr(), said.len() as u32, null_mut()) };
        if error != 0 {
            // SAFETY: as above.
            unsafe { mciGetErrorStringW(error, said.as_mut_ptr(), said.len() as u32) };
        }
        let end = said.iter().position(|c| *c == 0).unwrap_or(said.len());
        let said = String::from_utf16_lossy(&said[..end]);
        if error == 0 { Ok(said) } else { Err(said) }
    }

    pub struct Player {
        /// Kept until the device closed it.
        _file: SoundFile,
    }

    impl Player {
        pub fn start(_mime: &str, file: SoundFile) -> Result<Self, String> {
            let failed = |why: String| format!("音声を再生できませんでした（{}）", why.trim());
            let _ = mci("close hermesvoice");
            mci(&format!("open \"{}\" type mpegvideo alias hermesvoice", file.path().display())).map_err(failed)?;
            let player = Self { _file: file };
            mci("play hermesvoice").map_err(failed)?;
            Ok(player)
        }

        /// Whether it was played to its end.
        pub fn poll(&mut self) -> Result<bool, String> {
            let mode = mci("status hermesvoice mode").map_err(|_| "音声の再生が中断されました".to_string())?;
            Ok(mode == "stopped")
        }
    }

    impl Drop for Player {
        fn drop(&mut self) {
            let _ = mci("close hermesvoice");
        }
    }
}

#[cfg(not(windows))]
mod programs {
    use std::io::Read;
    use std::process::{Child, Command, Stdio};
    use std::sync::{Arc, Mutex};

    use super::{RATE, SoundFile};

    /// Those that write 16-bit mono samples to their output.
    fn recorders() -> [(&'static str, Vec<String>); 3] {
        let rate = RATE.to_string();
        let words = |list: &[&str]| list.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
        [
            ("parecord", words(&["--raw", "--format=s16le", &format!("--rate={rate}"), "--channels=1", "--latency-msec=100"])),
            ("arecord", words(&["-q", "-t", "raw", "-f", "S16_LE", "-r", &rate, "-c", "1"])),
            ("ffmpeg", words(&["-nostdin", "-loglevel", "quiet", "-f", "alsa", "-i", "default", "-ac", "1", "-ar", &rate, "-f", "s16le", "-"])),
        ]
    }

    /// With the sound file after these. One that does not know the file's kind says so by failing,
    /// and the next is tried.
    const PLAYERS: [(&str, &[&str]); 6] = [
        ("mpv", &["--no-video", "--no-terminal", "--"]),
        ("ffplay", &["-nodisp", "-autoexit", "-loglevel", "quiet"]),
        ("pw-play", &[]),
        ("paplay", &[]),
        ("mpg123", &["-q"]),
        ("aplay", &["-q"]),
    ];

    /// A program run for its output or its sound, ended with this.
    struct Running(Child);

    impl Drop for Running {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn run(program: &str, arguments: &[String], output: Stdio) -> Option<Running> {
        let mut command = Command::new(program);
        command.args(arguments).stdin(Stdio::null()).stdout(output).stderr(Stdio::null());
        command.spawn().ok().map(Running)
    }

    pub struct Recorder {
        /// The programs not tried yet.
        left: std::vec::IntoIter<(&'static str, Vec<String>)>,
        running: Option<Running>,
        samples: Arc<Mutex<Vec<u8>>>,
        /// Puts what the program writes in `samples`, until it ends.
        reader: Option<std::thread::JoinHandle<()>>,
    }

    impl Recorder {
        pub fn start() -> Result<Self, String> {
            let left = Vec::from(recorders()).into_iter();
            let mut recorder = Self { left, running: None, samples: Arc::default(), reader: None };
            recorder.next()?;
            Ok(recorder)
        }

        fn next(&mut self) -> Result<(), String> {
            self.running = None;
            for (program, arguments) in self.left.by_ref() {
                let Some(mut running) = run(program, &arguments, Stdio::piped()) else { continue };
                let Some(mut output) = running.0.stdout.take() else { continue };
                // Its own: what a program that failed wrote is not mixed in.
                let samples: Arc<Mutex<Vec<u8>>> = Arc::default();
                self.samples = Arc::clone(&samples);
                let reader = std::thread::spawn(move || {
                    let mut chunk = [0; 4096];
                    while let Ok(count @ 1..) = output.read(&mut chunk) {
                        if let Ok(mut samples) = samples.lock() {
                            samples.extend_from_slice(&chunk[..count]);
                        }
                    }
                });
                (self.running, self.reader) = (Some(running), Some(reader));
                return Ok(());
            }
            Err("録音できませんでした。マイクの接続と、parecord か arecord が入っているかを確認してください".into())
        }

        fn started(&self) -> bool {
            self.samples.lock().is_ok_and(|s| !s.is_empty())
        }

        pub fn poll(&mut self) -> Result<bool, String> {
            let ended = self.running.as_mut().is_none_or(|r| !matches!(r.0.try_wait(), Ok(None)));
            match (ended, self.started()) {
                (true, true) => Err("録音が中断されました".into()),
                (true, false) => self.next().map(|()| false),
                (false, started) => Ok(started),
            }
        }

        pub fn finish(mut self) -> Vec<u8> {
            self.running = None;
            // The last of it may still be on its way. Not waited for long: a program this one
            // started could hold the pipe open.
            let until = std::time::Instant::now() + std::time::Duration::from_millis(500);
            while self.reader.as_ref().is_some_and(|r| !r.is_finished()) && std::time::Instant::now() < until {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let mut samples = self.samples.lock().map(|mut s| std::mem::take(&mut *s)).unwrap_or_default();
            // Whole samples only.
            samples.truncate(samples.len() / 2 * 2);
            samples
        }
    }

    pub struct Player {
        left: std::slice::Iter<'static, (&'static str, &'static [&'static str])>,
        running: Option<Running>,
        /// After the program that reads it.
        file: SoundFile,
        wave: bool,
    }

    impl Player {
        pub fn start(mime: &str, file: SoundFile) -> Result<Self, String> {
            let mut player = Self { left: PLAYERS.iter(), running: None, file, wave: super::extension(mime) == "wav" };
            player.next()?;
            Ok(player)
        }

        fn next(&mut self) -> Result<(), String> {
            self.running = None;
            for (program, arguments) in self.left.by_ref() {
                // aplay plays the bytes of any other file as noise; mpg123 knows only its own kind.
                if (*program == "aplay" && !self.wave) || (*program == "mpg123" && self.wave) {
                    continue;
                }
                let arguments: Vec<String> =
                    arguments.iter().map(|a| (*a).to_string()).chain([self.file.path().to_string_lossy().into_owned()]).collect();
                if let Some(running) = run(program, &arguments, Stdio::null()) {
                    self.running = Some(running);
                    return Ok(());
                }
            }
            Err("音声を再生できませんでした。mpv か ffplay を入れてください".into())
        }

        pub fn poll(&mut self) -> Result<bool, String> {
            let Some(running) = &mut self.running else { return Ok(true) };
            match running.0.try_wait() {
                Ok(None) => Ok(false),
                Ok(Some(status)) if status.success() => Ok(true),
                _ => self.next().map(|()| false),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_is_a_wave_file_of_its_samples() {
        let file = wav(&[1, 0, 2, 0]);
        assert_eq!((&file[..4], &file[8..16], &file[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
        assert_eq!(u32::from_le_bytes(file[4..8].try_into().unwrap()) as usize, file.len() - 8);
        assert_eq!(u32::from_le_bytes(file[24..28].try_into().unwrap()), RATE);
        assert_eq!((u32::from_le_bytes(file[40..44].try_into().unwrap()), &file[44..]), (4, &[1, 0, 2, 0][..]));
    }

    #[test]
    fn a_sound_is_a_file_only_while_it_is_needed() {
        let file = SoundFile::new("audio/ogg; codecs=opus", b"abc").unwrap();
        let path = file.path().to_path_buf();
        assert_eq!((std::fs::read(&path).unwrap(), path.extension().unwrap().to_str()), (b"abc".to_vec(), Some("ogg")));
        drop(file);
        assert!(!path.exists());
        assert_eq!((extension("audio/mpeg"), extension("audio/x-wav"), extension("audio/flac")), ("mp3", "wav", "flac"));
    }

    /// Plays silence, so only on a machine with a sound device: `cargo test -- --ignored`.
    #[test]
    #[ignore = "needs a sound device"]
    fn a_sound_is_played_to_its_end_and_a_broken_one_fails() {
        use iced::futures::StreamExt;
        let voice = voice().unwrap();
        let mut events = voice.events();
        let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
        voice.play(1, "audio/wav".into(), wav(&vec![0; RATE as usize]));
        assert_eq!(runtime.block_on(events.next()), Some(VoiceEvent::Played { id: 1 }));
        voice.play(2, "audio/mpeg".into(), b"not sound".to_vec());
        let failed = runtime.block_on(events.next());
        assert!(matches!(failed, Some(VoiceEvent::Failed { id: 2, .. })), "{failed:?}");
    }

    /// Asks whether the format would be taken, without turning the microphone on.
    #[cfg(windows)]
    #[test]
    #[ignore = "needs a microphone"]
    fn the_microphone_takes_the_format() {
        use windows_sys::Win32::Media::Audio::{WAVE_FORMAT_QUERY, WAVE_MAPPER, waveInOpen};
        // SAFETY: a query opens nothing, so there is no handle to give.
        let taken = unsafe { waveInOpen(std::ptr::null_mut(), WAVE_MAPPER, &windows::format(), 0, 0, WAVE_FORMAT_QUERY) };
        assert_eq!(taken, 0);
    }
}
