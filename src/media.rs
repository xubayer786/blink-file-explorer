//! Video / audio playback for DirectLook using Windows Media Foundation for decoding
//! (every codec Windows can play: H.264, HEVC*, VP9, AV1*, MP3, AAC, FLAC, WMA, ...)
//! and WASAPI (via rodio) for audio output. No bundled codecs, no external player.

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::core::{HSTRING, PROPVARIANT};
use windows::Win32::Media::MediaFoundation::*;

struct Clock {
    base_ms: i64,
    started: Option<Instant>,
}

#[derive(Default, Clone)]
pub struct MediaInfo {
    pub ready: bool,
    pub has_video: bool,
    pub has_audio: bool,
    pub width: u32,
    pub height: u32,
    pub sample_rate: u32,
    pub channels: u32,
}

pub struct Shared {
    stop: AtomicBool,
    epoch: AtomicU64,
    pub duration_ms: AtomicI64,
    clock: Mutex<Clock>,
    pub volume: Mutex<f32>,
    pub muted: AtomicBool,
    pub ended: AtomicBool,
    pub error: Mutex<Option<String>>,
    pub info: Mutex<MediaInfo>,
    video_done: AtomicBool,
    audio_done: AtomicBool,
    /// Set while a seek waits for its first video frame; playback resumes when it arrives,
    /// so sound and picture start together instead of the clock running ahead.
    hold: AtomicBool,
    hold_since: Mutex<Option<Instant>>,
    /// The timeline is being dragged: show keyframes straight away, resume on release.
    scrub: AtomicBool,
    scrub_last: Mutex<Option<Instant>>,
    has_video: AtomicBool,
}

impl Shared {
    /// The clock is actually advancing (the decoding threads follow this).
    fn running(&self) -> bool {
        self.clock.lock().unwrap().started.is_some()
    }
    fn release_hold(&self) {
        if self.hold.swap(false, Ordering::SeqCst) {
            self.set_playing(true);
        }
    }
    pub fn now_ms(&self) -> i64 {
        let c = self.clock.lock().unwrap();
        match c.started {
            Some(s) => c.base_ms + s.elapsed().as_millis() as i64,
            None => c.base_ms,
        }
    }
    /// Playing as the user sees it (includes a seek that's about to resume).
    pub fn playing(&self) -> bool {
        self.running() || self.hold.load(Ordering::SeqCst)
    }
    fn set_playing(&self, on: bool) {
        if !on {
            self.hold.store(false, Ordering::SeqCst);
        }
        let mut c = self.clock.lock().unwrap();
        if on && c.started.is_none() {
            c.started = Some(Instant::now());
        } else if !on {
            if let Some(s) = c.started.take() {
                c.base_ms += s.elapsed().as_millis() as i64;
            }
        }
    }
    fn seek(&self, ms: i64) {
        let mut c = self.clock.lock().unwrap();
        c.base_ms = ms.max(0);
        if c.started.is_some() {
            if self.has_video.load(Ordering::Relaxed) {
                // Freeze the clock until the decoder has the frame at the new position.
                c.started = None;
                self.hold.store(true, Ordering::SeqCst);
                *self.hold_since.lock().unwrap() = Some(Instant::now());
            } else {
                c.started = Some(Instant::now());
            }
        }
        drop(c);
        self.ended.store(false, Ordering::Relaxed);
        self.video_done.store(false, Ordering::Relaxed);
        self.audio_done.store(false, Ordering::Relaxed);
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }
}

pub struct Player {
    pub shared: Arc<Shared>,
    frame: Arc<Mutex<Option<ColorImage>>>,
    tex: Option<TextureHandle>,
    pub path: PathBuf,
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
    }
}

pub fn mf_startup() {
    crate::shell::com_init_mta();
    unsafe {
        let _ = MFStartup(MF_VERSION, MFSTARTUP_FULL);
    }
}

unsafe fn make_reader(path: &Path, video_processing: bool) -> windows::core::Result<IMFSourceReader> {
    let build = |hw: bool| -> windows::core::Result<IMFSourceReader> {
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 3)?;
        let attrs = attrs.unwrap();
        if video_processing {
            attrs.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1)?;
        }
        if hw {
            // Let GPU decoders take part: seeking decodes from the previous keyframe up to
            // the target, which is several times faster in hardware.
            attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        }
        MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), &attrs)
    };
    if video_processing {
        if let Ok(r) = build(true) {
            return Ok(r);
        }
    }
    build(false)
}

unsafe fn duration_of(reader: &IMFSourceReader) -> i64 {
    match reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION) {
        Ok(pv) => u64::try_from(&pv).map(|v| (v / 10_000) as i64).unwrap_or(0),
        Err(_) => 0,
    }
}

/// Duration of any media file in ms (used for conversion progress).
pub fn probe_duration_ms(path: &Path) -> i64 {
    mf_startup();
    unsafe { make_reader(path, false).map(|r| duration_of(&r)).unwrap_or(0) }
}

unsafe fn seek_reader(reader: &IMFSourceReader, ms: i64) {
    let pv = PROPVARIANT::from(ms * 10_000);
    let _ = reader.SetCurrentPosition(&windows::core::GUID::zeroed(), &pv);
}

impl Player {
    pub fn open(path: &Path, ctx: &Context, autoplay: bool) -> Player {
        let shared = Arc::new(Shared {
            stop: AtomicBool::new(false),
            epoch: AtomicU64::new(0),
            duration_ms: AtomicI64::new(0),
            clock: Mutex::new(Clock { base_ms: 0, started: None }),
            volume: Mutex::new(0.8),
            muted: AtomicBool::new(false),
            ended: AtomicBool::new(false),
            error: Mutex::new(None),
            info: Mutex::new(MediaInfo::default()),
            video_done: AtomicBool::new(false),
            audio_done: AtomicBool::new(false),
            hold: AtomicBool::new(false),
            hold_since: Mutex::new(None),
            scrub: AtomicBool::new(false),
            scrub_last: Mutex::new(None),
            has_video: AtomicBool::new(false),
        });
        let frame = Arc::new(Mutex::new(None));
        {
            let shared = shared.clone();
            let frame = frame.clone();
            let ctx = ctx.clone();
            let path = path.to_path_buf();
            std::thread::Builder::new()
                .name("media-video".into())
                .spawn(move || {
                    mf_startup();
                    unsafe { video_thread(&path, &shared, &frame, &ctx, autoplay) };
                })
                .ok();
        }
        Player { shared, frame, tex: None, path: path.to_path_buf() }
    }

    pub fn info(&self) -> MediaInfo {
        self.shared.info.lock().unwrap().clone()
    }

    pub fn texture(&mut self, ctx: &Context) -> Option<TextureHandle> {
        if let Some(img) = self.frame.lock().unwrap().take() {
            match &mut self.tex {
                Some(t) => t.set(img, TextureOptions::LINEAR),
                None => self.tex = Some(ctx.load_texture("video-frame", img, TextureOptions::LINEAR)),
            }
        }
        self.tex.clone()
    }

    pub fn position_ms(&self) -> i64 {
        let d = self.duration_ms();
        let p = self.shared.now_ms();
        if d > 0 {
            p.min(d)
        } else {
            p
        }
    }
    pub fn duration_ms(&self) -> i64 {
        self.shared.duration_ms.load(Ordering::Relaxed)
    }
    pub fn playing(&self) -> bool {
        self.shared.playing()
    }
    pub fn toggle(&self) {
        if self.shared.ended.load(Ordering::Relaxed) {
            self.shared.seek(0);
            self.shared.set_playing(true);
            return;
        }
        let p = self.shared.playing();
        self.shared.set_playing(!p);
    }
    /// While the timeline is dragged: cheap keyframe seeks, at most every 60 ms.
    pub fn scrub_to(&self, ms: i64) {
        self.shared.scrub.store(true, Ordering::SeqCst);
        let due = {
            let mut last = self.shared.scrub_last.lock().unwrap();
            let ok = last.map(|t| t.elapsed().as_millis() >= 60).unwrap_or(true);
            if ok {
                *last = Some(Instant::now());
            }
            ok
        };
        if due {
            self.seek(ms);
        }
    }
    /// The timeline was released: one precise seek, then playback resumes.
    pub fn end_scrub(&self, ms: i64) {
        self.shared.scrub.store(false, Ordering::SeqCst);
        *self.shared.scrub_last.lock().unwrap() = None;
        self.seek(ms);
    }
    pub fn pause(&self) {
        self.shared.set_playing(false);
    }
    pub fn seek(&self, ms: i64) {
        let d = self.duration_ms();
        let ms = if d > 0 { ms.clamp(0, (d - 100).max(0)) } else { ms.max(0) };
        self.shared.seek(ms);
    }
    pub fn seek_rel(&self, delta: i64) {
        self.seek(self.position_ms() + delta);
    }
    pub fn set_volume(&self, v: f32) {
        *self.shared.volume.lock().unwrap() = v.clamp(0.0, 1.0);
    }
    pub fn volume(&self) -> f32 {
        *self.shared.volume.lock().unwrap()
    }
    pub fn toggle_mute(&self) {
        let m = self.shared.muted.load(Ordering::Relaxed);
        self.shared.muted.store(!m, Ordering::Relaxed);
    }
    pub fn error(&self) -> Option<String> {
        self.shared.error.lock().unwrap().clone()
    }
}

unsafe fn video_thread(path: &Path, shared: &Arc<Shared>, frame: &Arc<Mutex<Option<ColorImage>>>, ctx: &Context, autoplay: bool) {
    let reader = match make_reader(path, true) {
        Ok(r) => r,
        Err(e) => {
            *shared.error.lock().unwrap() = Some(format!("Windows can't play this file ({})", e.message()));
            shared.info.lock().unwrap().ready = true;
            ctx.request_repaint();
            return;
        }
    };
    let dur = duration_of(&reader);
    shared.duration_ms.store(dur, Ordering::Relaxed);

    let vs = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
    let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
    let mut has_video = reader.SetStreamSelection(vs, true).is_ok();
    let (mut w, mut h, mut stride) = (0u32, 0u32, 0i32);
    if has_video {
        let ok = (|| -> windows::core::Result<()> {
            let mt = MFCreateMediaType()?;
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
            reader.SetCurrentMediaType(vs, None, &mt)?;
            (w, h, stride) = video_format(&reader, vs)?;
            Ok(())
        })();
        has_video = ok.is_ok() && w > 0 && h > 0;
        // Cover art in audio files is exposed as a 1-frame "video" stream; ignore it.
        if has_video && dur > 0 {
            let ext = crate::util::ext_lower(&crate::util::file_name(path));
            if matches!(ext.as_str(), "mp3" | "m4a" | "flac" | "wma" | "aac" | "ogg" | "opus" | "wav") {
                has_video = false;
            }
        }
    }

    // Audio runs on its own thread with its own reader.
    let has_audio = {
        let probe = make_reader(path, false);
        match probe {
            Ok(r) => r.SetStreamSelection(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32, true).is_ok()
                && r.GetCurrentMediaType(MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32).is_ok(),
            Err(_) => false,
        }
    };
    {
        let mut info = shared.info.lock().unwrap();
        info.ready = true;
        info.has_video = has_video;
        info.has_audio = has_audio;
        info.width = w;
        info.height = h;
    }
    if !has_video && !has_audio {
        *shared.error.lock().unwrap() = Some("This file has no playable audio or video.".into());
        ctx.request_repaint();
        return;
    }
    if has_audio {
        let shared = shared.clone();
        let ctx = ctx.clone();
        let path = path.to_path_buf();
        std::thread::Builder::new()
            .name("media-audio".into())
            .spawn(move || {
                mf_startup();
                audio_thread(&path, &shared, &ctx);
            })
            .ok();
    } else {
        shared.audio_done.store(true, Ordering::Relaxed);
    }
    if autoplay {
        shared.set_playing(true);
    }
    ctx.request_repaint();

    if !has_video {
        shared.video_done.store(true, Ordering::Relaxed);
        // Watch for the end of audio-only playback.
        while !shared.stop.load(Ordering::Relaxed) {
            if dur > 0 && shared.now_ms() >= dur && shared.playing() {
                shared.set_playing(false);
                shared.seek(dur);
                shared.ended.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
            std::thread::sleep(Duration::from_millis(50));
            if shared.playing() {
                ctx.request_repaint();
            }
        }
        return;
    }

    shared.has_video.store(true, Ordering::Relaxed);
    let mut epoch = shared.epoch.load(Ordering::SeqCst);
    let mut need_first = true;
    let mut preview_shown = true;
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return;
        }
        let e = shared.epoch.load(Ordering::SeqCst);
        if e != epoch {
            epoch = e;
            seek_reader(&reader, shared.now_ms());
            need_first = true;
            preview_shown = false;
        }
        if !shared.running() && !need_first {
            std::thread::sleep(Duration::from_millis(15));
            continue;
        }
        if shared.video_done.load(Ordering::Relaxed) {
            // Seeked to (or past) the end: nothing to wait for.
            if !shared.scrub.load(Ordering::Relaxed) {
                shared.release_hold();
            }
            if dur > 0 && shared.now_ms() >= dur && shared.playing() {
                shared.set_playing(false);
                shared.ended.store(true, Ordering::Relaxed);
                ctx.request_repaint();
            }
            std::thread::sleep(Duration::from_millis(20));
            continue;
        }
        let mut flags = 0u32;
        let mut ts = 0i64;
        let mut sample: Option<IMFSample> = None;
        if reader.ReadSample(vs, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err() {
            shared.video_done.store(true, Ordering::Relaxed);
            continue;
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            shared.video_done.store(true, Ordering::Relaxed);
            if dur <= 0 {
                shared.set_playing(false);
                shared.ended.store(true, Ordering::Relaxed);
            }
            continue;
        }
        if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
            if let Ok(f) = video_format(&reader, vs) {
                (w, h, stride) = f;
            }
        }
        let Some(sample) = sample else { continue };
        let ts_ms = ts / 10_000;
        if need_first {
            // After a seek the reader lands on the previous keyframe: skip ahead to the target.
            // While scrubbing, show the keyframe at once so dragging feels live; give up
            // skipping after 1.5 s so a slow decoder never looks stuck.
            let target = shared.now_ms();
            let scrubbing = shared.scrub.load(Ordering::Relaxed);
            let waited = shared.hold_since.lock().unwrap().map(|t| t.elapsed().as_millis() > 1500).unwrap_or(false);
            if !scrubbing && !waited && ts_ms + 40 < target && target - ts_ms < 15_000 {
                // Show the keyframe once so the picture reacts instantly, then keep
                // decoding up to the exact target while the clock waits.
                if !preview_shown {
                    preview_shown = true;
                    if let Some(img) = sample_to_image(&sample, w, h, stride) {
                        *frame.lock().unwrap() = Some(img);
                        ctx.request_repaint();
                    }
                }
                continue;
            }
        } else {
            // Pace to the clock.
            loop {
                if shared.stop.load(Ordering::Relaxed) || shared.epoch.load(Ordering::SeqCst) != epoch {
                    break;
                }
                let now = shared.now_ms();
                if now + 4 >= ts_ms {
                    break;
                }
                std::thread::sleep(Duration::from_millis(((ts_ms - now) as u64).min(10)));
            }
            if shared.epoch.load(Ordering::SeqCst) != epoch {
                continue;
            }
            // Way behind: drop the frame to catch up.
            if shared.now_ms() - ts_ms > 120 {
                continue;
            }
        }
        let was_first = need_first;
        need_first = false;
        if let Some(img) = sample_to_image(&sample, w, h, stride) {
            *frame.lock().unwrap() = Some(img);
            ctx.request_repaint();
        }
        if was_first && !shared.scrub.load(Ordering::Relaxed) {
            shared.release_hold();
        }
    }
}

/// Frame size and row pitch (bytes; negative = bottom-up) of the decoded RGB32 stream.
/// Decoders pad frames (e.g. 1080p arrives as 1088 rows), so the pitch can't be derived
/// from the buffer length.
unsafe fn video_format(reader: &IMFSourceReader, vs: u32) -> windows::core::Result<(u32, u32, i32)> {
    let cur = reader.GetCurrentMediaType(vs)?;
    let fs = cur.GetUINT64(&MF_MT_FRAME_SIZE)?;
    let (w, h) = ((fs >> 32) as u32, (fs & 0xFFFF_FFFF) as u32);
    let stride = cur.GetUINT32(&MF_MT_DEFAULT_STRIDE).map(|s| s as i32).unwrap_or(w as i32 * 4);
    Ok((w, h, stride))
}

unsafe fn sample_to_image(sample: &IMFSample, w: u32, h: u32, pitch: i32) -> Option<ColorImage> {
    let flip = pitch < 0;
    let buf = sample.ConvertToContiguousBuffer().ok()?;
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut len = 0u32;
    buf.Lock(&mut ptr, None, Some(&mut len)).ok()?;
    let (w, h) = (w as usize, h as usize);
    let need = w * h * 4;
    let result = if (len as usize) < need || ptr.is_null() || ((pitch.unsigned_abs() as usize).max(w * 4) * h) > len as usize {
        None
    } else {
        let stride = (pitch.unsigned_abs() as usize).max(w * 4);
        let src = std::slice::from_raw_parts(ptr, len as usize);
        let mut px = vec![0u8; need];
        for y in 0..h {
            let sy = if flip { h - 1 - y } else { y };
            let row = &src[sy * stride..sy * stride + w * 4];
            let dst = &mut px[y * w * 4..(y + 1) * w * 4];
            for x in 0..w {
                dst[x * 4] = row[x * 4 + 2];
                dst[x * 4 + 1] = row[x * 4 + 1];
                dst[x * 4 + 2] = row[x * 4];
                dst[x * 4 + 3] = 255;
            }
        }
        Some(ColorImage::from_rgba_unmultiplied([w, h], &px))
    };
    let _ = buf.Unlock();
    result
}

fn audio_thread(path: &Path, shared: &Arc<Shared>, ctx: &Context) {
    use rodio::{buffer::SamplesBuffer, OutputStream, Sink};
    let Ok((_stream, handle)) = OutputStream::try_default() else {
        shared.audio_done.store(true, Ordering::Relaxed);
        return;
    };
    let Ok(sink) = Sink::try_new(&handle) else { return };
    unsafe {
        let Ok(reader) = make_reader(path, false) else { return };
        let as_ = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        let _ = reader.SetStreamSelection(as_, true);
        let fmt = (|| -> windows::core::Result<(u32, u32)> {
            let mt = MFCreateMediaType()?;
            mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            reader.SetCurrentMediaType(as_, None, &mt)?;
            let cur = reader.GetCurrentMediaType(as_)?;
            Ok((cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)?, cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)?))
        })();
        let Ok((channels, rate)) = fmt else {
            shared.audio_done.store(true, Ordering::Relaxed);
            return;
        };
        {
            let mut info = shared.info.lock().unwrap();
            info.channels = channels;
            info.sample_rate = rate;
        }
        let mut epoch = u64::MAX;
        let mut queued_until = 0i64;
        let mut was_playing = false;
        let mut pending: Vec<i16> = Vec::new();
        let mut pending_ts = 0i64;
        loop {
            if shared.stop.load(Ordering::Relaxed) {
                sink.stop();
                return;
            }
            let vol = if shared.muted.load(Ordering::Relaxed) { 0.0 } else { *shared.volume.lock().unwrap() };
            sink.set_volume(vol * vol);
            let e = shared.epoch.load(Ordering::SeqCst);
            let playing = shared.running();
            if e != epoch {
                epoch = e;
                // rodio's clear() also pauses the sink: restart it or seeking leaves it silent.
                sink.clear();
                if playing {
                    sink.play();
                }
                pending.clear();
                let target = shared.now_ms();
                seek_reader(&reader, target);
                queued_until = target;
                pending_ts = target;
                shared.audio_done.store(false, Ordering::Relaxed);
            }
            if playing != was_playing {
                if playing {
                    // Re-align: drop whatever was buffered while paused.
                    sink.clear();
                    let now = shared.now_ms();
                    seek_reader(&reader, now);
                    queued_until = now;
                    pending.clear();
                    pending_ts = now;
                    sink.play();
                    was_playing = true;
                    continue;
                } else {
                    sink.pause();
                }
                was_playing = playing;
            }
            if !playing {
                std::thread::sleep(Duration::from_millis(15));
                continue;
            }
            // Keep ~250ms of audio queued ahead of the clock.
            if queued_until - shared.now_ms() > 250 || shared.audio_done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(8));
                continue;
            }
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            if reader.ReadSample(as_, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err()
                || flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0
            {
                if !pending.is_empty() {
                    sink.append(SamplesBuffer::new(channels as u16, rate, std::mem::take(&mut pending)));
                }
                shared.audio_done.store(true, Ordering::Relaxed);
                continue;
            }
            let Some(sample) = sample else { continue };
            let ts_ms = ts / 10_000;
            let Ok(buf) = sample.ConvertToContiguousBuffer() else { continue };
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            if buf.Lock(&mut ptr, None, Some(&mut len)).is_err() {
                continue;
            }
            let s = std::slice::from_raw_parts(ptr as *const i16, len as usize / 2);
            // Skip audio that's before the seek target (we seek to keyframes).
            let frames = s.len() / channels.max(1) as usize;
            let dur_ms = frames as i64 * 1000 / rate.max(1) as i64;
            if ts_ms + dur_ms < pending_ts - 5 {
                let _ = buf.Unlock();
                continue;
            }
            let mut start = 0usize;
            if ts_ms < pending_ts {
                let skip_frames = ((pending_ts - ts_ms) * rate as i64 / 1000) as usize;
                start = (skip_frames * channels as usize).min(s.len());
            }
            pending.extend_from_slice(&s[start..]);
            let _ = buf.Unlock();
            let pend_ms = (pending.len() / channels.max(1) as usize) as i64 * 1000 / rate.max(1) as i64;
            if pend_ms >= 40 {
                sink.append(SamplesBuffer::new(channels as u16, rate, std::mem::take(&mut pending)));
                queued_until = ts_ms + dur_ms;
                pending_ts = queued_until;
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }
}

/// Decode any audio track Windows can read into a 16-bit PCM WAV file (native conversion).
pub fn decode_to_wav(path: &Path, out: &Path, progress: &dyn Fn(f32)) -> Result<(), String> {
    mf_startup();
    unsafe {
        let reader = make_reader(path, false).map_err(|e| e.message().to_string())?;
        let dur = duration_of(&reader).max(1);
        let as_ = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;
        let _ = reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false);
        reader.SetStreamSelection(as_, true).map_err(|_| "No audio track found.".to_string())?;
        let mt = MFCreateMediaType().map_err(|e| e.message().to_string())?;
        let _ = mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio);
        let _ = mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM);
        let _ = mt.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16);
        reader.SetCurrentMediaType(as_, None, &mt).map_err(|e| e.message().to_string())?;
        let cur = reader.GetCurrentMediaType(as_).map_err(|e| e.message().to_string())?;
        let ch = cur.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS).unwrap_or(2);
        let rate = cur.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND).unwrap_or(44100);
        use std::io::{Seek, SeekFrom, Write};
        let mut f = std::io::BufWriter::new(std::fs::File::create(out).map_err(|e| e.to_string())?);
        let header = |data_len: u32| -> Vec<u8> {
            let mut h = Vec::with_capacity(44);
            h.extend_from_slice(b"RIFF");
            h.extend_from_slice(&(36 + data_len).to_le_bytes());
            h.extend_from_slice(b"WAVEfmt ");
            h.extend_from_slice(&16u32.to_le_bytes());
            h.extend_from_slice(&1u16.to_le_bytes());
            h.extend_from_slice(&(ch as u16).to_le_bytes());
            h.extend_from_slice(&rate.to_le_bytes());
            h.extend_from_slice(&(rate * ch * 2).to_le_bytes());
            h.extend_from_slice(&((ch * 2) as u16).to_le_bytes());
            h.extend_from_slice(&16u16.to_le_bytes());
            h.extend_from_slice(b"data");
            h.extend_from_slice(&data_len.to_le_bytes());
            h
        };
        f.write_all(&header(0)).map_err(|e| e.to_string())?;
        let mut total: u64 = 0;
        loop {
            let mut flags = 0u32;
            let mut ts = 0i64;
            let mut sample: Option<IMFSample> = None;
            if reader.ReadSample(as_, 0, None, Some(&mut flags), Some(&mut ts), Some(&mut sample)).is_err() {
                break;
            }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
                break;
            }
            let Some(sample) = sample else { continue };
            let Ok(buf) = sample.ConvertToContiguousBuffer() else { continue };
            let mut ptr: *mut u8 = std::ptr::null_mut();
            let mut len = 0u32;
            if buf.Lock(&mut ptr, None, Some(&mut len)).is_ok() {
                let s = std::slice::from_raw_parts(ptr, len as usize);
                f.write_all(s).map_err(|e| e.to_string())?;
                total += len as u64;
                let _ = buf.Unlock();
            }
            progress(((ts / 10_000) as f32 / dur as f32).clamp(0.0, 1.0));
        }
        let mut file = f.into_inner().map_err(|e| e.to_string())?;
        file.seek(SeekFrom::Start(0)).map_err(|e| e.to_string())?;
        file.write_all(&header(total.min(u32::MAX as u64 - 64) as u32)).map_err(|e| e.to_string())?;
        Ok(())
    }
}
