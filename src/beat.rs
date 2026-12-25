//! 音乐律动：旁听系统正在播放的声音（回环采集），分成低音到高音五段，只算强弱，不保存也不传出任何声音。
//! 只在需要显示音乐条时运行，停止后线程退出。
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::{Relaxed, SeqCst}};
use std::time::{Duration, Instant};
use windows::core::{GUID, Result};
use windows::Win32::Media::Audio::Endpoints::IAudioMeterInformation;
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::*;

pub const N: usize = 5;
static ON: AtomicBool = AtomicBool::new(false);
static RUN: AtomicBool = AtomicBool::new(false);
/// 听不到（独占模式、没有声卡）时由界面退回到总音量
static DEAF: AtomicBool = AtomicBool::new(false);
static OUT: [AtomicU32; N] = [const { AtomicU32::new(0) }; N];

const WAVE_PCM: u16 = 1;
const WAVE_FLOAT: u16 = 3;
const WAVE_EXTENSIBLE: u16 = 0xFFFE;
const SUBTYPE_PCM: GUID = GUID::from_u128(0x00000001_0000_0010_8000_00aa00389b71);
const SUBTYPE_FLOAT: GUID = GUID::from_u128(0x00000003_0000_0010_8000_00aa00389b71);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Sample { Float32, Pcm16, Pcm24, Pcm32, Unknown }

/// 开始或停止旁听
pub fn want(on: bool) {
    ON.store(on, SeqCst);
    if on && !RUN.swap(true, SeqCst) {
        let ok = std::thread::Builder::new().name("beat".into()).stack_size(256 * 1024).spawn(|| {
            unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
            loop {
                while ON.load(SeqCst) {
                    let r = unsafe { listen() };
                    DEAF.store(r.is_err(), SeqCst);
                    put([0.0; N]);
                    // 输出设备换了马上重来；出错则隔一会儿再试
                    if r.is_err() { for _ in 0..20 { if ON.load(SeqCst) { std::thread::sleep(Duration::from_millis(100)); } } }
                }
                RUN.store(false, SeqCst);
                if !(ON.load(SeqCst) && !RUN.swap(true, SeqCst)) { break; }
            }
            unsafe { CoUninitialize(); }
        }).is_ok();
        if !ok { RUN.store(false, SeqCst); DEAF.store(true, SeqCst); }
    }
}
fn put(v: [f32; N]) { for (o, x) in OUT.iter().zip(v) { o.store(x.to_bits(), Relaxed); } }
/// 各段此刻的强弱 0..1；听不到时返回 None
pub fn bands() -> Option<[f32; N]> { (!DEAF.load(SeqCst)).then(|| std::array::from_fn(|i| f32::from_bits(OUT[i].load(Relaxed)))) }

/// 带通滤波器（峰值增益为 1）
struct Band { b: f32, a1: f32, a2: f32, x1: f32, x2: f32, y1: f32, y2: f32 }
impl Band {
    fn new(f: f32, rate: f32) -> Band {
        let w = std::f32::consts::TAU * (f / rate).min(0.45);
        let k = w.sin() / (2.0 * 0.9);
        let a0 = 1.0 + k;
        Band { b: k / a0, a1: -2.0 * w.cos() / a0, a2: (1.0 - k) / a0, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }
    fn step(&mut self, x: f32) -> f32 {
        let y = self.b * (x - self.x2) - self.a1 * self.y1 - self.a2 * self.y2;
        (self.x2, self.x1, self.y2, self.y1) = (self.x1, x, self.y1, y);
        y
    }
}

/// 把声音变成五段强弱。每段按自己最近几秒的最大值归一，所以小音量时一样有起伏
pub struct Meter { bands: [Band; N], top: [f32; N], sum: [f32; N], n: u32, chunk: u32 }
impl Meter {
    pub fn new(rate: f32) -> Meter { Meter { bands: [70.0, 230.0, 750.0, 2400.0, 7000.0].map(|f| Band::new(f, rate)), top: [0.0; N], sum: [0.0; N], n: 0, chunk: (rate * 0.012) as u32 } }
    pub fn push(&mut self, x: f32) -> Option<[f32; N]> {
        for (b, s) in self.bands.iter_mut().zip(&mut self.sum) { let y = b.step(x); *s += y * y; }
        self.n += 1;
        if self.n < self.chunk { return None; }
        let mut o = [0.0; N];
        for i in 0..N {
            let e = (self.sum[i] / self.n as f32).sqrt();
            // 约 4 秒降到一半
            self.top[i] = (self.top[i] * 0.998).max(e).max(0.0006);
            // 平方拉开强弱差别：鼓点明显，底噪不动
            let v = (e / self.top[i]).clamp(0.0, 1.0);
            o[i] = v * v * (3.0 - 2.0 * v);
            self.sum[i] = 0.0;
        }
        self.n = 0;
        Some(o)
    }
}

unsafe fn sample_kind(f: *const WAVEFORMATEX) -> Sample {
    let tag = (*f).wFormatTag;
    let bits = (*f).wBitsPerSample;
    let sub = if tag == WAVE_EXTENSIBLE && (*f).cbSize >= 22 {
        Some((*(f as *const WAVEFORMATEXTENSIBLE)).SubFormat)
    } else { None };
    let is_float = tag == WAVE_FLOAT || sub == Some(SUBTYPE_FLOAT);
    let is_pcm = tag == WAVE_PCM || sub == Some(SUBTYPE_PCM);
    match (is_float, is_pcm, bits) {
        (true, _, 32) => Sample::Float32,
        (_, true, 16) => Sample::Pcm16,
        (_, true, 24) => Sample::Pcm24,
        (_, true, 32) => Sample::Pcm32,
        _ => Sample::Unknown,
    }
}

unsafe fn read_sample(p: *const u8, idx: usize, ch: usize, kind: Sample) -> f32 {
    if ch == 0 { return 0.0; }
    let sum: f32 = (0..ch).map(|k| {
        let s = idx * ch + k;
        match kind {
            Sample::Float32 => (p as *const f32).add(s).read_unaligned(),
            Sample::Pcm16 => (p as *const i16).add(s).read_unaligned() as f32 / 32768.0,
            Sample::Pcm24 => {
                let b = p.add(s * 3);
                let v = ((b.read() as i32) << 8 | (b.add(1).read() as i32) << 16 | (b.add(2).read() as i32) << 24) >> 8;
                v as f32 / 8388608.0
            }
            Sample::Pcm32 => (p as *const i32).add(s).read_unaligned() as f32 / 2147483648.0,
            Sample::Unknown => 0.0,
        }
    }).sum();
    sum / ch as f32
}

unsafe fn endpoint_id(d: &IMMDevice) -> Result<String> {
    let p = d.GetId()?;
    let s = p.to_string().unwrap_or_default();
    CoTaskMemFree(Some(p.0 as _));
    Ok(s)
}

unsafe fn endpoint_peak(d: &IMMDevice) -> f32 {
    d.Activate::<IAudioMeterInformation>(CLSCTX_ALL, None)
        .ok()
        .and_then(|m| m.GetPeakValue().ok())
        .unwrap_or(0.0)
}

/// 优先默认媒体输出设备；若它无声而其他输出设备正在播放，切到正在播放的设备
unsafe fn pick_device(en: &IMMDeviceEnumerator) -> Result<IMMDevice> {
    let def = en.GetDefaultAudioEndpoint(eRender, eMultimedia)
        .or_else(|_| en.GetDefaultAudioEndpoint(eRender, eConsole))?;
    if endpoint_peak(&def) > 0.0005 { return Ok(def); }
    if let Ok(all) = en.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) {
        for i in 0..all.GetCount().unwrap_or(0) {
            if let Ok(d) = all.Item(i) {
                if endpoint_peak(&d) > 0.0005 { return Ok(d); }
            }
        }
    }
    Ok(def)
}

unsafe fn listen() -> Result<()> {
    let en: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
    let dev = pick_device(&en)?;
    let me = endpoint_id(&dev)?;
    let def_id = || en.GetDefaultAudioEndpoint(eRender, eMultimedia)
        .or_else(|_| en.GetDefaultAudioEndpoint(eRender, eConsole))
        .and_then(|d| endpoint_id(&d));
    let def = def_id().unwrap_or_else(|_| me.clone());
    let c: IAudioClient = dev.Activate(CLSCTX_ALL, None)?;
    let f = c.GetMixFormat()?;
    let (ch, rate, kind) = ((*f).nChannels as usize, (*f).nSamplesPerSec, sample_kind(f));
    let r = c.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, 1_000_000, 0, f, None);
    CoTaskMemFree(Some(f as _));
    r?;
    let cap: IAudioCaptureClient = c.GetService()?;
    c.Start()?;
    let mut m = Meter::new(rate as f32);
    let (mut heard, mut check) = (Instant::now(), Instant::now());
    while ON.load(SeqCst) {
        std::thread::sleep(Duration::from_millis(9));
        while cap.GetNextPacketSize()? > 0 {
            let (mut p, mut n, mut fl) = (std::ptr::null_mut(), 0u32, 0u32);
            cap.GetBuffer(&mut p, &mut n, &mut fl, None, None)?;
            let quiet = fl & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let mut active = false;
            for i in 0..n as usize {
                let x = if quiet { 0.0 } else { read_sample(p as *const u8, i, ch, kind) };
                let x = if x.is_finite() { x } else { 0.0 };
                if x.abs() > 1e-5 { active = true; }
                if let Some(v) = m.push(x) { put(v); }
            }
            cap.ReleaseBuffer(n)?;
            if !quiet && active { heard = Instant::now(); }
        }
        if heard.elapsed() > Duration::from_millis(120) { put([0.0; N]); }
        if check.elapsed() > Duration::from_secs(2) {
            check = Instant::now();
            // 换了默认输出设备，或者当前设备无声而别的设备在播放：回到外层重新打开
            if def_id().is_ok_and(|d| d != def) { break; }
            if heard.elapsed() > Duration::from_secs(2) && pick_device(&en).and_then(|d| endpoint_id(&d)).is_ok_and(|id| id != me) { break; }
        }
    }
    let _ = c.Stop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn feed(m: &mut Meter, f: f32, amp: f32, n: usize) -> [f32; N] {
        let mut o = [0.0; N];
        for i in 0..n { if let Some(v) = m.push(amp * (i as f32 * f * std::f32::consts::TAU / 48000.0).sin()) { o = v; } }
        o
    }
    #[test]
    fn bands_follow_pitch() {
        // 先让每段都听到过声音，再单独放低音、高音
        for (f, i) in [(70.0, 0), (7000.0, 4)] {
            let mut m = Meter::new(48000.0);
            for f in [70.0, 230.0, 750.0, 2400.0, 7000.0] { feed(&mut m, f, 0.3, 9600); }
            let v = feed(&mut m, f, 0.3, 9600);
            assert!(v[i] > 0.8 && v.iter().enumerate().all(|(k, x)| k == i || *x < 0.5), "{f}: {v:?}");
            // 停下来很快归零
            assert!(feed(&mut m, f, 0.0, 9600).iter().all(|x| *x < 0.02));
        }
    }
    #[test]
    fn decode_samples() {
        unsafe {
            let f32s = [0.5f32, -0.5f32];
            assert!((read_sample(f32s.as_ptr() as *const u8, 0, 2, Sample::Float32) - 0.0).abs() < 1e-6);
            let i16s = [16384i16, 16384i16];
            assert!((read_sample(i16s.as_ptr() as *const u8, 0, 2, Sample::Pcm16) - 0.5).abs() < 1e-4);
            let i24s: [u8; 3] = [0x00, 0x00, 0x40]; // +0.5 in 24-bit signed LE
            assert!((read_sample(i24s.as_ptr(), 0, 1, Sample::Pcm24) - 0.5).abs() < 1e-4);
            let i32s = [i32::MAX / 2];
            assert!((read_sample(i32s.as_ptr() as *const u8, 0, 1, Sample::Pcm32) - 0.5).abs() < 1e-4);

            let mut ex = WAVEFORMATEXTENSIBLE::default();
            ex.Format.wFormatTag = WAVE_EXTENSIBLE;
            ex.Format.wBitsPerSample = 32;
            ex.Format.cbSize = 22;
            ex.SubFormat = SUBTYPE_PCM;
            assert_eq!(sample_kind(&ex.Format), Sample::Pcm32);
            ex.SubFormat = SUBTYPE_FLOAT;
            assert_eq!(sample_kind(&ex.Format), Sample::Float32);
        }
    }
}
