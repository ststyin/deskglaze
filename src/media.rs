//! 正在播放：订阅系统媒体会话事件，不轮询；没有插件用到时线程不启动。
//! 对网易云音乐等未接入或未完整更新 SMTC 的播放器，结合音频会话与窗口标题自动识别。
//! 歌词先找本地 lyrics\歌手 - 歌名.lrc；插件写明 lyrics=online 时才联网查询（QQ 音乐、lrclib.net）并缓存到本地。
use crate::tasks::Pixels;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{implement, BOOL, GUID, Interface, PCWSTR, Ref, Result};
use windows::Foundation::TypedEventHandler;
use windows::Media::Control::*;
use windows::Win32::Foundation::*;
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, PostMessageW};

type Session = GlobalSystemMediaTransportControlsSession;
type Manager = GlobalSystemMediaTransportControlsSessionManager;
type Status = GlobalSystemMediaTransportControlsSessionPlaybackStatus;

#[derive(Clone, Default)]
pub struct Now {
    pub title: String,
    pub artist: String,
    pub playing: bool,
    /// 秒；at 时刻的播放位置
    pos: f64,
    pub dur: f64,
    at: Option<Instant>,
    pub cover: Option<Pixels>,
    /// 换歌或封面更新时递增
    pub rev: u64,
    lyrics: Vec<(f64, String)>,
    /// 封面主色；播放器是否允许拖进度；播放器的应用标识
    pub tone: u32,
    pub seek: bool,
    pub app: String,
}

static NOW: Mutex<Option<Now>> = Mutex::new(None);
static TX: Mutex<Option<Sender<Msg>>> = Mutex::new(None);
static UI: AtomicIsize = AtomicIsize::new(0);
static LYRICS: AtomicBool = AtomicBool::new(false);
static ONLINE: AtomicBool = AtomicBool::new(false);

#[derive(PartialEq)]
enum Msg { Session, Props, State, Audio, AudioDev, Tick, /** 歌词查到了：(歌, 歌词) */ Lyric(String, Vec<(f64, String)>), Seek(f64), Stop }

/// 按启用的插件决定是否工作
pub fn want(on: bool, lyrics: bool, online: bool, ui: HWND) {
    UI.store(ui.0 as isize, Relaxed);
    let more = (lyrics && !LYRICS.swap(lyrics, Relaxed)) | (online && !ONLINE.swap(online, Relaxed));
    LYRICS.store(lyrics, Relaxed);
    ONLINE.store(online, Relaxed);
    let mut tx = TX.lock().unwrap();
    match (&*tx, on) {
        (Some(t), false) => { let _ = t.send(Msg::Stop); *tx = None; *NOW.lock().unwrap() = None; }
        (Some(t), true) if more => { let _ = t.send(Msg::Session); }
        (None, true) => {
            let (t, r) = channel();
            let me = t.clone();
            if std::thread::Builder::new().stack_size(512 * 1024).spawn(move || work(me, r)).is_ok() { *tx = Some(t); }
        }
        _ => {}
    }
}

/// 自检用：假装正在播放
#[cfg(feature = "shot")]
static FAKE: AtomicBool = AtomicBool::new(false);
#[cfg(feature = "shot")]
pub fn fake(playing: bool) {
    FAKE.store(true, Relaxed);
    let px: Vec<u8> = (0..64 * 64).flat_map(|i| { let (x, y) = (i % 64, i / 64); [(200 - x * 2) as u8, (60 + y) as u8, (x * 3 + 40) as u8, 255] }).collect();
    *NOW.lock().unwrap() = Some(Now {
        title: if std::env::var_os("DESKGLAZE_DPI").is_some() { "星光旅行" } else { "星光旅行 | icon=x" }.into(), artist: "示例歌手".into(), playing, pos: 62.0, dur: 269.0, at: Some(Instant::now()), cover: Some((64, px)), rev: 7,
        lyrics: vec![(60.0, "这里显示正在唱的歌词".into()), (68.0, "下一句歌词会提前出现在这里".into()), (76.0, "再下一句".into())], tone: 0xC85A3C, seek: true, app: "QQMusic.exe".into(),
    });
    tell();
}

pub fn get<R>(f: impl FnOnce(&Now) -> R) -> Option<R> { NOW.lock().unwrap().as_ref().map(f) }
/// 跳到某处，k 为 0..1
pub fn seek(k: f64) {
    // 先按新位置显示，播放器稍后上报的真实位置会再校正
    if let Some(n) = NOW.lock().unwrap().as_mut() { (n.pos, n.at) = (k * n.dur, Some(Instant::now())); }
    if let Some(t) = &*TX.lock().unwrap() { let _ = t.send(Msg::Seek(k)); } }
pub fn playing() -> bool { get(|n| n.playing).unwrap_or(false) }

impl Now {
    pub fn position(&self) -> f64 {
        let p = self.pos + if self.playing { self.at.map(|a| a.elapsed().as_secs_f64()).unwrap_or(0.0) } else { 0.0 };
        if self.dur > 0.0 { p.clamp(0.0, self.dur) } else { p.max(0.0) }
    }
    pub fn name(&self) -> String { if self.artist.is_empty() { self.title.clone() } else { format!("{} - {}", self.title, self.artist) } }
    /// 全部歌词和正在唱的是第几句
    pub fn lines(&self) -> (&[(f64, String)], Option<usize>) { self.lines_at(self.position()) }
    pub fn lines_at(&self, p: f64) -> (&[(f64, String)], Option<usize>) { (&self.lyrics, self.lyrics.partition_point(|l| l.0 <= p + 0.15).checked_sub(1)) }
    /// (当前这句歌词, 距离下一句的秒数)
    pub fn lyric(&self) -> (Option<&str>, Option<f64>) {
        let p = self.position() + 0.15;
        let i = self.lyrics.partition_point(|l| l.0 <= p);
        (i.checked_sub(1).map(|i| self.lyrics[i].1.as_str()).filter(|s| !s.is_empty()), self.lyrics.get(i).map(|l| l.0 - p))
    }
}
pub fn mmss(s: f64) -> String { format!("{}:{:02}", s as u64 / 60, s as u64 % 60) }

fn tell() { unsafe { let _ = PostMessageW(Some(HWND(UI.load(Relaxed) as _)), crate::WM_NOTE, WPARAM(crate::NOTE_MEDIA), LPARAM(0)); } }

#[derive(PartialEq)]
struct Snap { title: String, artist: String, playing: bool, rev: u64, lyrics: usize, seek: bool }
fn snap() -> Option<Snap> {
    get(|n| Snap { title: n.title.clone(), artist: n.artist.clone(), playing: n.playing, rev: n.rev, lyrics: n.lyrics.len(), seek: n.seek })
}

fn same_session(a: &Session, b: &Session) -> bool {
    a.cast::<windows::core::IUnknown>().ok().zip(b.cast::<windows::core::IUnknown>().ok())
        .is_some_and(|(x, y)| x.as_raw() == y.as_raw())
}

fn session_playing(s: &Session) -> bool {
    s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok() == Some(Status::Playing)
}

/// 选择最合适的系统媒体会话：优先正在播放的会话（当前会话优先），避免后台暂停的浏览器盖住播放器
pub(crate) fn pick_session(m: &Manager) -> Option<Session> {
    let cur = m.GetCurrentSession().ok();
    if let Some(c) = &cur {
        if session_playing(c) { return cur; }
    }
    if let Ok(all) = m.GetSessions() {
        for s in &all {
            if session_playing(&s) { return Some(s); }
        }
        if cur.is_some() { return cur; }
        return all.into_iter().next();
    }
    cur
}

fn is_cloudmusic_name(s: &str) -> bool {
    let base = s.trim_end_matches('\\').rsplit('\\').next().unwrap_or(s);
    base.eq_ignore_ascii_case("cloudmusic.exe") || s.to_lowercase().contains("cloudmusic")
}

/// 解析网易云音乐主窗口标题（常见格式："歌名 - 歌手" 或 "歌名 - 歌手 - 网易云音乐"）
fn parse_cloudmusic_title(raw: &str) -> Option<(String, String)> {
    let mut s = raw.trim();
    for suf in [" - 网易云音乐", " - NetEase Cloud Music", " - CloudMusic"] {
        if let Some(x) = s.strip_suffix(suf) { s = x.trim(); break; }
    }
    if s.is_empty() || matches!(s, "网易云音乐" | "NetEase Cloud Music" | "CloudMusic" | "桌面歌词" | "迷你播放器") {
        return None;
    }
    if let Some((title, artist)) = s.rsplit_once(" - ") {
        let (t, a) = (title.trim(), artist.trim());
        if !t.is_empty() && !a.is_empty() {
            return Some((t.to_string(), a.to_string()));
        }
    }
    Some((s.to_string(), String::new()))
}

/// 查找网易云音乐主窗口及其当前歌曲（即使最小化到托盘也能读取）
pub(crate) fn cloudmusic_window() -> Option<(HWND, Option<(String, String)>)> {
    struct Ctx { host: Option<(HWND, Option<(String, String)>)>, other: Option<(HWND, Option<(String, String)>)>, pids: HashMap<u32, bool> }
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        let ctx = &mut *(lp.0 as *mut Ctx);
        let cls = crate::tasks::class_of(h);
        let raw = crate::tasks::title_of(h);
        if cls == "OrpheusBrowserHost" {
            let pid = crate::taskbar::pid_of(h);
            let ok = *ctx.pids.entry(pid).or_insert_with(|| crate::tasks::exe_of(pid).is_some_and(|e| is_cloudmusic_name(&e)));
            if ok {
                let parsed = parse_cloudmusic_title(&raw);
                if parsed.is_some() || ctx.host.is_none() { ctx.host = Some((h, parsed)); }
                if ctx.host.as_ref().is_some_and(|b| b.1.is_some()) { return FALSE; }
            }
        } else if !raw.is_empty() && ctx.host.is_none() && ctx.other.as_ref().is_none_or(|b| b.1.is_none()) {
            if let Some(parsed) = parse_cloudmusic_title(&raw) {
                let pid = crate::taskbar::pid_of(h);
                let ok = *ctx.pids.entry(pid).or_insert_with(|| crate::tasks::exe_of(pid).is_some_and(|e| is_cloudmusic_name(&e)));
                if ok && !matches!(cls.as_str(), "Default IME" | "MSCTFIME UI") {
                    ctx.other = Some((h, Some(parsed)));
                }
            }
        }
        TRUE
    }
    let mut ctx = Ctx { host: None, other: None, pids: HashMap::new() };
    unsafe { let _ = EnumWindows(Some(cb), LPARAM(&mut ctx as *mut _ as isize)); }
    ctx.host.or(ctx.other)
}

fn cloudmusic_track() -> Option<(String, String)> { cloudmusic_window().and_then(|w| w.1) }

fn app_label(app: &str) -> String {
    if is_cloudmusic_name(app) { return "网易云音乐".into(); }
    let base = app.rsplit('\\').next().unwrap_or(app).trim_end_matches(".exe");
    if base.is_empty() { "正在播放".into() } else { base.into() }
}

// ---------- WASAPI 音频会话监听（网易云音乐无 SMTC 或状态异常时补位） ----------

#[implement(IMMNotificationClient)]
struct DevCb(Sender<Msg>);
impl IMMNotificationClient_Impl for DevCb_Impl {
    fn OnDeviceStateChanged(&self, _: &PCWSTR, _: DEVICE_STATE) -> Result<()> { let _ = self.0.send(Msg::AudioDev); Ok(()) }
    fn OnDeviceAdded(&self, _: &PCWSTR) -> Result<()> { let _ = self.0.send(Msg::AudioDev); Ok(()) }
    fn OnDeviceRemoved(&self, _: &PCWSTR) -> Result<()> { let _ = self.0.send(Msg::AudioDev); Ok(()) }
    fn OnDefaultDeviceChanged(&self, flow: EDataFlow, _: ERole, _: &PCWSTR) -> Result<()> {
        if flow == eRender { let _ = self.0.send(Msg::AudioDev); }
        Ok(())
    }
    fn OnPropertyValueChanged(&self, _: &PCWSTR, _: &PROPERTYKEY) -> Result<()> { Ok(()) }
}

#[implement(IAudioSessionNotification)]
struct SessNotif(Sender<Msg>);
impl IAudioSessionNotification_Impl for SessNotif_Impl {
    fn OnSessionCreated(&self, _: Ref<IAudioSessionControl>) -> Result<()> { let _ = self.0.send(Msg::Audio); Ok(()) }
}

#[implement(IAudioSessionEvents)]
struct SessEv(Sender<Msg>);
impl IAudioSessionEvents_Impl for SessEv_Impl {
    fn OnDisplayNameChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> { Ok(()) }
    fn OnIconPathChanged(&self, _: &PCWSTR, _: *const GUID) -> Result<()> { Ok(()) }
    fn OnSimpleVolumeChanged(&self, _: f32, _: BOOL, _: *const GUID) -> Result<()> { Ok(()) }
    fn OnChannelVolumeChanged(&self, _: u32, _: *const f32, _: u32, _: *const GUID) -> Result<()> { Ok(()) }
    fn OnGroupingParamChanged(&self, _: *const GUID, _: *const GUID) -> Result<()> { Ok(()) }
    fn OnStateChanged(&self, _: AudioSessionState) -> Result<()> { let _ = self.0.send(Msg::Audio); Ok(()) }
    fn OnSessionDisconnected(&self, _: AudioSessionDisconnectReason) -> Result<()> { let _ = self.0.send(Msg::Audio); Ok(()) }
}

struct MgrWatch { mgr: IAudioSessionManager2, notif: IAudioSessionNotification }
impl Drop for MgrWatch {
    fn drop(&mut self) { unsafe { let _ = self.mgr.UnregisterSessionNotification(&self.notif); } }
}

struct CmAudio {
    raw: usize,
    exe: String,
    ctrl: IAudioSessionControl,
    meter: Option<IAudioMeterInformation>,
    ev: IAudioSessionEvents,
}
impl Drop for CmAudio {
    fn drop(&mut self) { unsafe { let _ = self.ctrl.UnregisterAudioSessionNotification(&self.ev); } }
}

#[derive(Default)]
struct CmProbe { any_active: bool, audio_playing: bool, peak: f32, exe: String }

struct AudioMonitor {
    tx: Sender<Msg>,
    en: IMMDeviceEnumerator,
    dev_cb: IMMNotificationClient,
    mgrs: Vec<MgrWatch>,
    cm: Vec<CmAudio>,
    pids: HashMap<u32, (u64, Option<String>)>,
    last_sound: Option<Instant>,
}
impl Drop for AudioMonitor {
    fn drop(&mut self) {
        self.cm.clear();
        self.mgrs.clear();
        unsafe { let _ = self.en.UnregisterEndpointNotificationCallback(&self.dev_cb); }
    }
}
impl AudioMonitor {
    fn new(tx: &Sender<Msg>) -> Option<AudioMonitor> {
        unsafe {
            let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
            let dev_cb: IMMNotificationClient = DevCb(tx.clone()).into();
            let _ = en.RegisterEndpointNotificationCallback(&dev_cb);
            let mut m = AudioMonitor { tx: tx.clone(), en, dev_cb, mgrs: vec![], cm: vec![], pids: HashMap::new(), last_sound: None };
            m.rebuild_devices();
            Some(m)
        }
    }
    fn is_cm(pids: &mut HashMap<u32, (u64, Option<String>)>, pid: u32) -> Option<String> {
        if pid == 0 { return None; }
        let start = crate::tasks::start_of(pid);
        if let Some((s, e)) = pids.get(&pid) {
            if *s == start { return e.clone(); }
        }
        let exe = crate::tasks::exe_of(pid).filter(|e| is_cloudmusic_name(e));
        pids.insert(pid, (start, exe.clone()));
        if pids.len() > 256 { pids.retain(|&p, _| p == pid); }
        exe
    }
    fn rebuild_devices(&mut self) {
        self.cm.clear();
        self.mgrs.clear();
        unsafe {
            let Ok(all) = self.en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else { return };
            for i in 0..all.GetCount().unwrap_or(0) {
                let Ok(dev) = all.Item(i) else { continue };
                let Ok(mgr) = dev.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
                let notif: IAudioSessionNotification = SessNotif(self.tx.clone()).into();
                if mgr.RegisterSessionNotification(&notif).is_ok() {
                    self.mgrs.push(MgrWatch { mgr, notif });
                }
            }
        }
        self.scan_sessions();
    }
    fn scan_sessions(&mut self) {
        self.cm.retain(|c| unsafe { c.ctrl.GetState() }.is_ok_and(|s| s != AudioSessionStateExpired));
        let mut added = vec![];
        for w in &self.mgrs {
            unsafe {
                let Ok(en) = w.mgr.GetSessionEnumerator() else { continue };
                for i in 0..en.GetCount().unwrap_or(0) {
                    let Ok(ctrl) = en.GetSession(i) else { continue };
                    if ctrl.GetState().ok() == Some(AudioSessionStateExpired) { continue; }
                    let Ok(unk) = ctrl.cast::<windows::core::IUnknown>() else { continue };
                    let raw = unk.as_raw() as usize;
                    if self.cm.iter().any(|c| c.raw == raw) || added.iter().any(|c: &CmAudio| c.raw == raw) { continue; }
                    let Ok(c2) = ctrl.cast::<IAudioSessionControl2>() else { continue };
                    let Ok(pid) = c2.GetProcessId() else { continue };
                    let Some(exe) = Self::is_cm(&mut self.pids, pid) else { continue };
                    let meter = ctrl.cast::<IAudioMeterInformation>().ok();
                    let ev: IAudioSessionEvents = SessEv(self.tx.clone()).into();
                    if ctrl.RegisterAudioSessionNotification(&ev).is_ok() {
                        added.push(CmAudio { raw, exe, ctrl, meter, ev });
                    }
                }
            }
        }
        self.cm.extend(added);
    }
    fn probe(&mut self) -> CmProbe {
        self.cm.retain(|c| unsafe { c.ctrl.GetState() }.is_ok_and(|s| s != AudioSessionStateExpired));
        let (mut any_active, mut peak, mut exe) = (false, 0.0f32, String::new());
        for c in &self.cm {
            if unsafe { c.ctrl.GetState() }.ok() == Some(AudioSessionStateActive) {
                any_active = true;
                if exe.is_empty() { exe = c.exe.clone(); }
                if let Some(m) = &c.meter {
                    peak = peak.max(unsafe { m.GetPeakValue() }.unwrap_or(0.0));
                }
            }
        }
        let audio_playing = if !any_active {
            self.last_sound = None;
            false
        } else if peak > 0.0005 {
            self.last_sound = Some(Instant::now());
            true
        } else {
            self.last_sound.is_some_and(|t| t.elapsed() < Duration::from_millis(1800))
        };
        CmProbe { any_active, audio_playing, peak, exe }
    }
}

struct Watch { s: Session, t: [i64; 3] }
impl Watch {
    fn new(s: Session, tx: &Sender<Msg>) -> Watch {
        let (a, b, c) = (tx.clone(), tx.clone(), tx.clone());
        let t = [
            s.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| { let _ = a.send(Msg::Props); Ok(()) })).unwrap_or(0),
            s.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| { let _ = b.send(Msg::State); Ok(()) })).unwrap_or(0),
            s.TimelinePropertiesChanged(&TypedEventHandler::new(move |_, _| { let _ = c.send(Msg::State); Ok(()) })).unwrap_or(0),
        ];
        Watch { s, t }
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        let _ = self.s.RemoveMediaPropertiesChanged(self.t[0]);
        let _ = self.s.RemovePlaybackInfoChanged(self.t[1]);
        let _ = self.s.RemoveTimelinePropertiesChanged(self.t[2]);
    }
}

fn collect_watches(m: &Manager, tx: &Sender<Msg>) -> Vec<Watch> {
    let mut out: Vec<Watch> = vec![];
    if let Ok(all) = m.GetSessions() {
        for s in &all {
            if !out.iter().any(|w| same_session(&w.s, &s)) { out.push(Watch::new(s, tx)); }
        }
    }
    if let Ok(c) = m.GetCurrentSession() {
        if !out.iter().any(|w| same_session(&w.s, &c)) { out.push(Watch::new(c, tx)); }
    }
    out
}

fn work(tx: Sender<Msg>, rx: std::sync::mpsc::Receiver<Msg>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let Some(m) = Manager::RequestAsync().ok().and_then(|o| o.join().ok()) else { return };
    let (t1, t2) = (tx.clone(), tx.clone());
    let tok1 = m.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| { let _ = t1.send(Msg::Session); Ok(()) })).unwrap_or(0);
    let tok2 = m.SessionsChanged(&TypedEventHandler::new(move |_, _| { let _ = t2.send(Msg::Session); Ok(()) })).unwrap_or(0);
    let mut watches: Vec<Watch> = vec![];
    let mut active_raw: usize = 0;
    let mut audio = AudioMonitor::new(&tx);
    let mut song = String::new();
    let mut smtc_paused_at: Option<Instant> = None;
    let mut using_cm = false;
    let mut msg = Msg::Session;
    #[allow(unused_assignments)]
    loop {
        // 播放器常一次触发好几个事件，合并处理
        if msg != Msg::Tick { std::thread::sleep(Duration::from_millis(40)); }
        let (mut props, mut again, mut stop, mut found, mut notify) = (false, false, false, None, false);
        let (mut rescan_audio, mut rebuild_dev) = (false, false);
        for n in std::iter::once(msg).chain(rx.try_iter()) {
            match n {
                Msg::Stop => { stop = true; break; }
                Msg::Session => { props = true; again = true; notify = true; }
                Msg::Props => { props = true; notify = true; }
                Msg::State => { notify = true; }
                Msg::Audio => { rescan_audio = true; }
                Msg::AudioDev => { rebuild_dev = true; }
                Msg::Tick => {}
                Msg::Lyric(k, v) => { found = Some((k, v)); notify = true; }
                Msg::Seek(k) => if let Some(s) = pick_session(&m) { let d = get(|n| n.dur).unwrap_or(0.0); let _ = s.TryChangePlaybackPositionAsync((k * d * 1e7) as i64).and_then(|o| o.join()); },
            }
        }
        if stop { break; }
        if rebuild_dev { if let Some(a) = &mut audio { a.rebuild_devices(); } }
        else if rescan_audio || again { if let Some(a) = &mut audio { a.scan_sessions(); } }
        if again { watches = collect_watches(&m, &tx); }
        let active = pick_session(&m);
        let raw = active.as_ref().and_then(|s| s.cast::<windows::core::IUnknown>().ok().map(|u| u.as_raw() as usize)).unwrap_or(0);
        if raw != active_raw {
            active_raw = raw;
            props = true;
            if active.is_none() { song.clear(); }
        }
        let smtc_status = active.as_ref().and_then(|s| s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok());
        match smtc_status {
            Some(Status::Paused | Status::Stopped) => { if smtc_paused_at.is_none() { smtc_paused_at = Some(Instant::now()); } }
            _ => smtc_paused_at = None,
        }
        let cm = audio.as_mut().map(|a| a.probe()).unwrap_or_default();
        let before = snap();
        let smtc_playing = smtc_status == Some(Status::Playing);
        if smtc_playing {
            using_cm = false;
            update_smtc(active.as_ref(), props, false, &mut song, &tx);
        } else if cm.audio_playing {
            let smtc_is_cm = active.as_ref().and_then(|s| s.SourceAppUserModelId().ok()).is_some_and(|a| is_cloudmusic_name(&a.to_string()));
            if smtc_is_cm {
                using_cm = false;
                let allow = !matches!(smtc_status, Some(Status::Paused | Status::Stopped))
                    || (smtc_paused_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(700)) && cm.peak > 0.0005);
                update_smtc(active.as_ref(), props, allow, &mut song, &tx);
            } else {
                using_cm = true;
                update_cloudmusic(true, &cm.exe, &mut song, &tx);
            }
        } else if using_cm {
            if cloudmusic_track().is_some() {
                update_cloudmusic(false, &cm.exe, &mut song, &tx);
            } else {
                using_cm = false;
                update_smtc(active.as_ref(), props, false, &mut song, &tx);
            }
        } else {
            update_smtc(active.as_ref(), props, false, &mut song, &tx);
        }
        if let (Some((k, v)), Some(n)) = (found, NOW.lock().unwrap().as_mut()) { if k == song { n.lyrics = v; } }
        let after = snap();
        if before != after || notify { tell(); }
        // 网易云音乐活动会话期间短间隔核对波形与窗口切歌；空闲时彻底阻塞，零占用
        msg = if cm.any_active && !smtc_playing {
            match rx.recv_timeout(Duration::from_millis(350)) {
                Ok(Msg::Stop) => break,
                Ok(n) => n,
                Err(RecvTimeoutError::Timeout) => Msg::Tick,
                Err(RecvTimeoutError::Disconnected) => break,
            }
        } else {
            match rx.recv() { Ok(Msg::Stop) | Err(_) => break, Ok(n) => n }
        };
    }
    drop(audio);
    drop(watches);
    let _ = m.RemoveCurrentSessionChanged(tok1);
    let _ = m.RemoveSessionsChanged(tok2);
}

fn spawn_lyrics(artist: &str, title: &str, dur: f64, key: &str, tx: &Sender<Msg>) {
    if title.is_empty() || !LYRICS.load(Relaxed) { return; }
    // 联网可能要几秒，另开线程查，不耽误歌名和进度
    let (a, t, k, tx) = (artist.to_string(), title.to_string(), key.to_string(), tx.clone());
    let _ = std::thread::Builder::new().stack_size(256 * 1024).spawn(move || {
        let v = lyrics(&a, &t, dur);
        if !v.is_empty() { let _ = tx.send(Msg::Lyric(k, v)); }
    });
}

fn update_smtc(s: Option<&Session>, props: bool, force_playing: bool, song: &mut String, tx: &Sender<Msg>) {
    #[cfg(feature = "shot")]
    if FAKE.load(Relaxed) { return; }
    let Some(s) = s else { *NOW.lock().unwrap() = None; return };
    let mut n = NOW.lock().unwrap().take().unwrap_or_default();
    let prev_pos = n.position();
    let (prev_dur, prev_at) = (n.dur, n.at);
    let was_playing = n.playing;
    n.playing = force_playing || s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).ok() == Some(Status::Playing);
    n.seek = s.GetPlaybackInfo().and_then(|i| i.Controls()).and_then(|c| c.IsPlaybackPositionEnabled()).unwrap_or(false);
    let s_app = s.SourceAppUserModelId().map(|s| s.to_string()).unwrap_or_default();
    let app_changed = n.app != s_app;
    n.app = s_app;
    let mut fresh = false;
    if props || n.title.is_empty() || app_changed {
        if let Some(p) = s.TryGetMediaPropertiesAsync().ok().and_then(|o| o.join().ok()) {
            n.title = p.Title().unwrap_or_default().to_string();
            n.artist = p.Artist().unwrap_or_default().to_string();
            if n.title.is_empty() && n.playing && is_cloudmusic_name(&n.app) {
                if let Some((t, a)) = cloudmusic_track() { (n.title, n.artist) = (t, a); }
            }
            if n.title.is_empty() && n.playing { n.title = app_label(&n.app); }
            let key = format!("{}\n{}", n.artist, n.title);
            fresh = key != *song;
            if fresh { n.lyrics.clear(); }
            if fresh || n.cover.is_none() {
                let c = p.Thumbnail().ok().and_then(|t| cover(&t));
                if fresh || c.is_some() { n.tone = c.as_ref().map(|c| crate::wall::tone(&c.1)).unwrap_or(0); n.cover = c; n.rev += 1; }
            }
            if fresh { *song = key; }
        }
    }
    if let Ok(t) = s.GetTimelineProperties() {
        let sec = |d: windows::core::Result<windows::Foundation::TimeSpan>| d.map(|d| d.Duration as f64 / 1e7).unwrap_or(0.0);
        let (dur, pos) = (sec(t.EndTime()), sec(t.Position()));
        if dur > 0.0 || pos > 0.0 {
            n.dur = dur;
            n.pos = pos;
            // 播放器上报位置的时刻可能早于现在，补上差值
            let late = t.LastUpdatedTime().map(|u| (now_filetime() - u.UniversalTime) as f64 / 1e7).unwrap_or(0.0);
            if n.playing && (0.0..3600.0).contains(&late) { n.pos += late; }
            n.at = Some(Instant::now());
        } else if !fresh && prev_dur == 0.0 && prev_at.is_some() {
            n.dur = 0.0;
            n.pos = if was_playing || n.playing { prev_pos } else { n.pos };
            n.at = Some(Instant::now());
        } else {
            (n.dur, n.pos, n.at) = (0.0, 0.0, Some(Instant::now()));
        }
    }
    if fresh { spawn_lyrics(&n.artist, &n.title, n.dur, song, tx); }
    *NOW.lock().unwrap() = (!n.title.is_empty()).then_some(n);
}

fn update_cloudmusic(playing: bool, exe: &str, song: &mut String, tx: &Sender<Msg>) {
    #[cfg(feature = "shot")]
    if FAKE.load(Relaxed) { return; }
    let mut n = NOW.lock().unwrap().take().unwrap_or_default();
    let prev_pos = n.position();
    let (title, artist) = cloudmusic_track().unwrap_or_else(|| {
        if !playing && !n.title.is_empty() { (n.title.clone(), n.artist.clone()) } else { ("网易云音乐".into(), String::new()) }
    });
    let key = format!("{artist}\n{title}");
    let fresh = key != *song;
    let same_app = is_cloudmusic_name(&n.app);
    if fresh || !same_app {
        n.lyrics.clear();
        n.cover = None;
        n.tone = 0;
        n.rev += 1;
        n.dur = 0.0;
        n.pos = 0.0;
        n.seek = false;
    } else {
        n.pos = prev_pos;
    }
    n.title = title;
    n.artist = artist;
    n.playing = playing;
    n.at = Some(Instant::now());
    if !exe.is_empty() { n.app = exe.into(); } else if !is_cloudmusic_name(&n.app) { n.app = "cloudmusic.exe".into(); }
    if fresh {
        *song = key;
        if n.title != "网易云音乐" { spawn_lyrics(&n.artist, &n.title, 0.0, song, tx); }
    }
    *NOW.lock().unwrap() = (!n.title.is_empty()).then_some(n);
}

fn now_filetime() -> i64 {
    let f = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    (f.dwHighDateTime as i64) << 32 | f.dwLowDateTime as i64
}

fn cover(r: &windows::Storage::Streams::IRandomAccessStreamReference) -> Option<Pixels> {
    use windows::Storage::Streams::*;
    let s = r.OpenReadAsync().ok()?.join().ok()?;
    let n = s.Size().ok()?;
    if n == 0 || n > 8 << 20 { return None; }
    let d = DataReader::CreateDataReader(&s.GetInputStreamAt(0).ok()?).ok()?;
    d.LoadAsync(n as u32).ok()?.join().ok()?;
    let mut b = vec![0u8; n as usize];
    d.ReadBytes(&mut b).ok()?;
    crate::tasks::image_bytes(&b, 128)
}

// ---------- 歌词 ----------

fn dir() -> PathBuf { crate::config::dir().join("lyrics") }

fn curl(url: &str) -> Option<String> {
    crate::sys::exec(&format!("curl.exe -sf --max-time 8 -e https://y.qq.com/ \"{url}\""), &crate::config::dir(), 10, 64).ok()
}
/// 比较歌名用：去掉空格和括号里的说明，不分大小写
fn plain(s: &str) -> String {
    let mut deep = 0;
    s.to_lowercase().chars().filter(|c| { match c { '(' | '（' | '[' | '【' => deep += 1, ')' | '）' | ']' | '】' => { deep -= 1; return false; } _ => {} } deep <= 0 && !c.is_whitespace() }).collect()
}
/// 搜索结果里最像的一首：歌名、歌手要对得上，时长越接近越好（同名的现场版、翻唱很多）
fn best(s: &str, artist: &str, title: &str, dur: f64) -> Option<String> {
    let (a, t) = (plain(artist), plain(title));
    s.split("\"albumid\":").skip(1).filter_map(|x| {
        let (mid, name) = (json_str(x, "songmid")?, json_str(x, "songname")?);
        let sec: f64 = x.split("\"interval\":").nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
        let who = x.split("\"singer\":").nth(1).unwrap_or("").split(']').next().unwrap_or("").split("\"name\":").skip(1).filter_map(|n| json_str(&format!("\"n\":{n}"), "n")).map(|n| plain(&n)).any(|n| !n.is_empty() && (a.contains(&n) || n.contains(&a)));
        let same = plain(&name) == t;
        if !who || !same && !plain(&name).contains(&t) && !t.contains(&plain(&name)) { return None; }
        let off = if dur > 0.0 { (sec - dur).abs() } else { 0.0 };
        Some((mid, off + if same { 0.0 } else { 20.0 } + if name.to_lowercase() == title.to_lowercase() { 0.0 } else { 2.0 }))
    }).min_by(|a, b| a.1.total_cmp(&b.1)).filter(|b| b.1 < 40.0).map(|b| b.0)
}
/// QQ 音乐的公开歌词，中文歌最全
fn from_qq(artist: &str, title: &str, dur: f64) -> Option<String> {
    let s = curl(&format!("https://c.y.qq.com/soso/fcgi-bin/client_search_cp?format=json&n=8&p=1&cr=1&w={}", enc(&format!("{title} {artist}"))))?;
    let mid = best(&s, artist, title, dur)?;
    let l = json_str(&curl(&format!("https://c.y.qq.com/lyric/fcgi-bin/fcg_query_lyric_new.fcg?songmid={}&format=json&nobase64=1", enc(&mid)))?, "lyric")?;
    let l = l.replace("&apos;", "'").replace("&quot;", "\"").replace("&lt;", "<").replace("&gt;", ">").replace("&nbsp;", " ").replace("&#10;", "\n").replace("&amp;", "&");
    (parse_lrc(&l).len() > 2).then_some(l)
}

fn lyrics(artist: &str, title: &str, dur: f64) -> Vec<(f64, String)> {
    let name: String = format!("{artist} - {title}").chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).take(120).collect();
    let f = dir().join(format!("{name}.lrc"));
    if let Ok(s) = std::fs::read_to_string(&f) { return parse_lrc(&s); }
    if !ONLINE.load(Relaxed) || artist.is_empty() { return vec![]; }
    // 参数全部百分号编码，歌名里的引号等字符不会影响命令行
    let l = from_qq(artist, title, dur).or_else(|| json_str(&curl(&format!("https://lrclib.net/api/get?artist_name={}&track_name={}", enc(artist), enc(title)))?, "syncedLyrics"));
    let Some(l) = l else { return vec![] };
    let _ = std::fs::create_dir_all(dir());
    let _ = std::fs::write(f, &l);
    parse_lrc(&l)
}

pub fn enc(s: &str) -> String { s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect() }

/// 从 JSON 中取一个字符串字段
fn json_str(s: &str, key: &str) -> Option<String> {
    let k = format!("\"{key}\":");
    let mut c = s[s.find(&k)? + k.len()..].trim_start().strip_prefix('"')?.chars();
    let mut u: Vec<u16> = vec![];
    let mut b = [0; 2];
    loop {
        match c.next()? {
            '"' => return Some(String::from_utf16_lossy(&u)),
            '\\' => match c.next()? {
                'n' => u.push(10),
                'r' | 't' | 'b' | 'f' => u.push(32),
                'u' => { let h: String = c.by_ref().take(4).collect(); u.push(u16::from_str_radix(&h, 16).ok()?); }
                x => u.extend_from_slice(x.encode_utf16(&mut b)),
            },
            x => u.extend_from_slice(x.encode_utf16(&mut b)),
        }
    }
}

fn parse_lrc(s: &str) -> Vec<(f64, String)> {
    let mut v = vec![];
    for l in s.lines() {
        let (mut r, mut at) = (l.trim(), vec![]);
        while let Some((t, rest)) = r.strip_prefix('[').and_then(|x| x.split_once(']')) {
            let Some(x) = t.split_once(':').and_then(|(m, s)| Some(m.parse::<u32>().ok()? as f64 * 60.0 + s.replace(':', ".").parse::<f64>().ok()?)) else { break };
            at.push(x);
            r = rest.trim();
        }
        for t in at { v.push((t, r.to_string())); }
    }
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lrc() {
        let v = parse_lrc("[ar:x]\n[00:01.50]一\n[00:10.00][01:00.0]二\n[00:05]\n乱七八糟");
        assert_eq!(v.iter().map(|x| (x.0, x.1.as_str())).collect::<Vec<_>>(), [(1.5, "一"), (5.0, ""), (10.0, "二"), (60.0, "二")]);
        let n = Now { lyrics: v, pos: 7.0, ..Default::default() };
        assert_eq!(n.lyric().0, None);
        let n = Now { pos: 12.0, ..n };
        assert_eq!(n.lyric().0, Some("二"));
        assert!((n.lyric().1.unwrap() - 47.85).abs() < 0.01);
    }
    #[test]
    fn choose() {
        // 取自真实的搜索结果格式
        let song = |mid: &str, name: &str, sec: u32, who: &str| format!(r#"{{"albumid":1,"albumname":"x","interval":{sec},"singer":[{{"id":1,"mid":"m","name":"{who}","name_hilight":"y"}}],"songid":2,"songmid":"{mid}","songname":"{name}","songname_hilight":"z"}}"#);
        let s = format!("[{}]", [song("live", "三国恋 (Live)", 157, "Tank吕建忠"), song("ok", "三国恋", 246, "Tank吕建忠"), song("cover", "三国恋", 246, "别人")].join(","));
        assert_eq!(best(&s, "Tank吕建忠", "三国恋", 246.2).as_deref(), Some("ok"));
        assert_eq!(best(&s, "Tank吕建忠", "三国恋", 157.0).as_deref(), Some("live"));
        assert_eq!(best(&s, "周杰伦", "三国恋", 246.0), None);
        assert_eq!(best(&s, "Tank吕建忠", "晴天", 246.0), None);
        assert_eq!(plain("晴天 (Live版) "), "晴天");
    }
    #[test]
    fn json() {
        let s = r#"{"id":1,"plainLyrics":null,"syncedLyrics":"[00:01.00] \"a\"\n[00:02.00] \u4f60\ud83d\ude00"}"#;
        assert_eq!(json_str(s, "syncedLyrics").unwrap(), "[00:01.00] \"a\"\n[00:02.00] 你😀");
        assert_eq!(json_str(s, "plainLyrics"), None);
        assert_eq!(json_str(r#"{"a":"断"#, "a"), None);
        assert_eq!(enc("a\"&你"), "a%22%26%E4%BD%A0");
    }
    #[test]
    fn cloudmusic_titles() {
        assert_eq!(parse_cloudmusic_title("晴天 - 周杰伦"), Some(("晴天".into(), "周杰伦".into())));
        assert_eq!(parse_cloudmusic_title("三国恋 (Live) - Tank - 网易云音乐"), Some(("三国恋 (Live)".into(), "Tank".into())));
        assert_eq!(parse_cloudmusic_title("网易云音乐"), None);
        assert_eq!(parse_cloudmusic_title("  "), None);
        assert!(is_cloudmusic_name("C:\\Program Files\\NetEase\\CloudMusic\\cloudmusic.exe"));
        assert!(is_cloudmusic_name("cloudmusic.exe"));
        assert!(!is_cloudmusic_name("QQMusic.exe"));
    }
}
