//! 真正的液态玻璃：实时取得屏幕画面，在显卡上按凸透镜折射后显示在玻璃区域。
//! 系统自带的背景模糊只能整块模糊，做不出边缘弯折，所以要自己捕获画面。
//! 玻璃折射的画面里不能有我们自己，但截图、录屏、会议共享屏幕时又必须能看到我们，所以分两路：
//! 系统的屏幕捕获只用来判断哪里变了；真正取景走放大镜接口，它可以只对自己排除指定的窗口。
//! 独立线程；玻璃后面的画面没变就不重画；没有可见的玻璃时停止捕获。
use crate::config::log;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use windows::core::{s, Interface, Result, HRESULT};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::Com::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Magnification::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// 设备与交换链可以跨线程使用；立即上下文只在本模块的线程里用
#[derive(Clone)]
struct Free<T>(T);
unsafe impl<T> Send for Free<T> {}

struct Core { dev: Free<ID3D11Device>, wake: isize, gen: usize, ui: isize }
/// 一块玻璃：窗口位置（屏幕物理像素）、窗口内的圆角矩形、模糊强度
#[derive(Clone)]
struct Slot { id: usize, x: i32, y: i32, w: i32, h: i32, shapes: Vec<([f32; 4], f32)>, blur: f32, scale: f32, chain: Free<IDXGISwapChain1>, on: bool, dirty: bool, first_frame: FirstFrame }

/// 只有要求等待首帧的面板才延后切换画刷。尺寸改变时交换链要重新分配。
#[derive(Clone, Copy, Default)]
struct FirstFrame {
    notify: Option<usize>,
    pending: bool,
    /// 只等第一帧。能拖动大小的面板若每次都等，会在模糊与折射之间来回闪
    once: bool,
}

impl FirstFrame {
    fn resize(&mut self) { self.pending = self.notify.is_some(); }

    // 正在取景时布局可能又变了，这次提交不能解除新布局的等待。
    fn presented(&mut self, dirty: bool) -> Option<usize> {
        if dirty || !self.pending { return None; }
        self.pending = false;
        if self.once { self.notify.take() } else { self.notify }
    }
}

static CORE: Mutex<Option<Core>> = Mutex::new(None);
static SLOTS: Mutex<Vec<Slot>> = Mutex::new(Vec::new());
static NEXT: AtomicUsize = AtomicUsize::new(1);
/// 自检统计：捕获到的帧数、实际重画的次数
pub static SEEN: AtomicU32 = AtomicU32::new(0);
pub static DREW: AtomicU32 = AtomicU32::new(0);

/// 取景时要略过的窗口（我们自己的）
static KIN: Mutex<Vec<isize>> = Mutex::new(Vec::new());
pub fn hide(h: HWND, on: bool) {
    let mut v = KIN.lock().unwrap();
    v.retain(|x| *x != h.0 as isize);
    if on { v.push(h.0 as isize); }
}

pub fn on() -> bool { CORE.lock().unwrap().is_some() }
fn wake() { if let Some(c) = &*CORE.lock().unwrap() { unsafe { let _ = SetEvent(HANDLE(c.wake as _)); } } }

/// 开关；返回是否成功
pub fn set(want: bool, ui: HWND) -> bool {
    if want == on() { return true; }
    if !want {
        wake();
        *CORE.lock().unwrap() = None;
        return true;
    }
    let make = || -> Result<Core> {
        let mut dev = None;
        unsafe {
            D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut dev), None, None)?;
            let dev = dev.ok_or_else(windows::core::Error::empty)?;
            Ok(Core { dev: Free(dev), wake: CreateEventW(None, false, true, None)?.0 as isize, gen: NEXT.fetch_add(1, Relaxed), ui: ui.0 as isize })
        }
    };
    match make() {
        Ok(c) => {
            let (dev, ev, gen) = (c.dev.clone(), c.wake, c.gen);
            *CORE.lock().unwrap() = Some(c);
            let ok = std::thread::Builder::new().name("lens".into()).spawn(move || {
                let dev = dev;
                unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
                if let Err(e) = run(&dev.0, ev, gen) {
                    log(&format!("液态玻璃停止: {e}"));
                    let mut c = CORE.lock().unwrap();
                    if c.as_ref().is_some_and(|c| c.gen == gen) {
                        let ui = c.take().unwrap().ui;
                        unsafe { let _ = PostMessageW(Some(HWND(ui as _)), crate::WM_NOTE, WPARAM(crate::NOTE_LENS), LPARAM(0)); }
                    }
                }
                unsafe { let _ = CloseHandle(HANDLE(ev as _)); }
            }).is_ok();
            if !ok { *CORE.lock().unwrap() = None; }
            ok
        }
        Err(e) => { log(&format!("液态玻璃不可用: {e}")); false }
    }
}

/// 界面线程持有的一块玻璃
pub struct Pane { id: usize, pub chain: IDXGISwapChain1 }
impl Pane {
    pub fn new(scale: f32) -> Option<Pane> {
        let dev = CORE.lock().unwrap().as_ref()?.dev.clone().0;
        let chain = unsafe {
            let f: IDXGIFactory2 = dev.cast::<IDXGIDevice>().ok()?.GetAdapter().ok()?.GetParent().ok()?;
            f.CreateSwapChainForComposition(&dev, &DXGI_SWAP_CHAIN_DESC1 { Width: 8, Height: 8, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT, BufferCount: 2, SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED, ..Default::default() }, None)
        };
        let chain = chain.map_err(|e| log(&format!("液态玻璃画布: {e}"))).ok()?;
        let id = NEXT.fetch_add(1, Relaxed);
        SLOTS.lock().unwrap().push(Slot { id, x: 0, y: 0, w: 0, h: 0, shapes: vec![], blur: 1.0, scale, chain: Free(chain.clone()), on: false, dirty: false, first_frame: FirstFrame::default() });
        Some(Pane { id, chain })
    }
    fn edit(&self, f: impl FnOnce(&mut Slot) -> bool) {
        let hit = SLOTS.lock().unwrap().iter_mut().find(|s| s.id == self.id).is_some_and(|s| { let d = f(s); s.dirty |= d; d });
        if hit { wake(); }
    }
    pub fn place(&self, x: i32, y: i32, w: i32, h: i32) {
        self.edit(|s| {
            let changed = (s.x, s.y, s.w, s.h) != (x, y, w, h);
            if (s.w, s.h) != (w, h) {
                s.first_frame.resize();
                // place 和 shapes 分两次更新。等新裁剪区域到达再按新尺寸取景。
                if s.first_frame.pending { s.shapes.clear(); }
            }
            (s.x, s.y, s.w, s.h) = (x, y, w, h);
            changed
        });
    }
    /// 窗口尺寸变化前登记。消息只负责唤醒，是否可以用画刷由各自的 Slot 决定。
    pub fn notify_on_present(&self, note: usize, once: bool) {
        if let Some(s) = SLOTS.lock().unwrap().iter_mut().find(|s| s.id == self.id) {
            (s.first_frame.notify, s.first_frame.once) = (Some(note), once);
        }
    }
    /// 圆角矩形用窗口内的物理像素表示；blur 0..1。返回是否可以切到折射画刷。
    pub fn shapes(&self, v: Vec<([f32; 4], f32)>, blur: f32) -> bool {
        let mut ready = false;
        self.edit(|s| {
            ready = !s.first_frame.pending;
            let changed = s.shapes != v || s.blur != blur;
            s.shapes = v;
            s.blur = blur;
            changed
        });
        ready
    }
    pub fn show(&self, on: bool) { self.edit(|s| { let d = s.on != on; s.on = on; d }); }
    /// 自检：读回玻璃的像素（宽, 高, BGRA）
    #[cfg(feature = "shot")]
    pub fn read(&self) -> Option<(u32, u32, Vec<u8>)> {
        let (tx, rx) = std::sync::mpsc::channel();
        *GRAB.lock().unwrap() = Some((self.id, tx));
        self.edit(|_| true);
        rx.recv_timeout(Duration::from_secs(2)).ok()
    }
}
impl Drop for Pane { fn drop(&mut self) { SLOTS.lock().unwrap().retain(|s| s.id != self.id); wake(); } }
#[cfg(feature = "shot")]
#[allow(clippy::type_complexity)]
static GRAB: Mutex<Option<(usize, std::sync::mpsc::Sender<(u32, u32, Vec<u8>)>)>> = Mutex::new(None);

// ---------- 显卡 ----------

/// 边缘一圈按圆弧截面的透镜向内折射，红绿蓝折射率略有不同；光从左上来，亮边随法线变化
const SHADER: &str = r#"
Texture2D t : register(t0); SamplerState s : register(s0);
cbuffer C : register(b0) { float4 box; float2 off; float2 tex; float rad; float band; float push; float lod; };
float4 vs(uint i : SV_VertexID) : SV_Position { return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0, 1); }
float sd(float2 p) { float2 h = box.zw * .5; float2 q = abs(p - box.xy - h) - h + rad; return length(max(q, 0)) + min(max(q.x, q.y), 0) - rad; }
float3 at(float2 p, float l) { return t.SampleLevel(s, (p + off) / tex, l).rgb; }
float3 soft(float2 p) {
  if (lod < .05) return at(p, 0);
  float r = exp2(lod) * .8; float3 c = at(p, lod) * .16;
  [unroll] for (int i = 0; i < 6; i++) { float a = i * 1.0472; float2 d = float2(cos(a), sin(a)); c += at(p + d * r, lod) * .085 + at(p + float2(-d.y, d.x) * r * 1.9, lod) * .055; }
  return c;
}
float4 ps(float4 v : SV_Position) : SV_Target {
  float2 p = v.xy; float d = -sd(p); float cov = saturate(d + .5);
  if (cov <= 0) discard;
  float e = 1 - saturate(d / band);
  float2 n = float2(sd(p + float2(.5, 0)) - sd(p - float2(.5, 0)), sd(p + float2(0, .5)) - sd(p - float2(0, .5)));
  n /= max(length(n), .001);
  float m = push * (1 - sqrt(saturate(1 - e * e)));
  float3 c = e > .02 ? float3(soft(p - n * m * .9).r, soft(p - n * m).g, soft(p - n * m * 1.1).b) : soft(p);
  float l = dot(c, float3(.2126, .7152, .0722));
  c = l + (c - l) * 1.3;
  float g = dot(n, float2(-.55, -.835));
  c += pow(abs(g), 2.5) * smoothstep(.72, 1, e) * (g > 0 ? .34 : .20);
  c -= smoothstep(.0, .8, e) * (1 - smoothstep(.8, 1, e)) * .05;
  return float4(saturate(c) * cov, cov);
}"#;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Consts { rect: [f32; 4], off: [f32; 2], tex: [f32; 2], rad: f32, band: f32, push: f32, lod: f32 }

/// 比较画面是否变化用的层级：每格代表 16×16 像素
const CELL: u32 = 4;

struct BackTex { tex: ID3D11Texture2D, srv: ID3D11ShaderResourceView, w: u32, h: u32 }

fn compile(entry: windows::core::PCSTR, target: windows::core::PCSTR) -> Result<Vec<u8>> {
    let (mut b, mut err) = (None, None);
    unsafe {
        let r = D3DCompile(SHADER.as_ptr() as _, SHADER.len(), None, None, None, entry, target, 0, 0, &mut b, Some(&mut err));
        if let Some(e) = err.filter(|_| r.is_err()) { log(&format!("着色器: {}", String::from_utf8_lossy(std::slice::from_raw_parts(e.GetBufferPointer() as *const u8, e.GetBufferSize())))); }
        r?;
        let b = b.ok_or_else(windows::core::Error::empty)?;
        Ok(std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize()).to_vec())
    }
}

impl BackTex {
    fn new(dev: &ID3D11Device, w: u32, h: u32) -> Result<BackTex> {
        let none = windows::core::Error::empty;
        unsafe {
            let d = D3D11_TEXTURE2D_DESC { Width: w, Height: h, MipLevels: 6, ArraySize: 1, Format: DXGI_FORMAT_B8G8R8A8_UNORM, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Usage: D3D11_USAGE_DEFAULT, BindFlags: (D3D11_BIND_SHADER_RESOURCE.0 | D3D11_BIND_RENDER_TARGET.0) as u32, CPUAccessFlags: 0, MiscFlags: D3D11_RESOURCE_MISC_GENERATE_MIPS.0 as u32 };
            let (mut tex, mut srv) = (None, None);
            dev.CreateTexture2D(&d, None, Some(&mut tex))?;
            let tex = tex.ok_or_else(none)?;
            dev.CreateShaderResourceView(&tex, None, Some(&mut srv))?;
            Ok(BackTex { tex, srv: srv.ok_or_else(none)?, w, h })
        }
    }
}

fn cell_dim(r: RECT) -> (i32, i32) {
    let c = (1 << CELL) - 1;
    (((r.right - r.left + c) >> CELL).max(1), ((r.bottom - r.top + c) >> CELL).max(1))
}

fn mark_rect(diff: &mut [bool], cw: i32, ch: i32, r: RECT) {
    if r.right <= r.left || r.bottom <= r.top || cw <= 0 || ch <= 0 { return; }
    let c = 1 << CELL;
    let (x0, y0) = ((r.left / c).clamp(0, cw), (r.top / c).clamp(0, ch));
    let (x1, y1) = (((r.right + c - 1) / c).clamp(0, cw), ((r.bottom + c - 1) / c).clamp(0, ch));
    for y in y0..y1 {
        let row = (y * cw) as usize;
        for x in x0..x1 {
            diff[row + x as usize] = true;
        }
    }
}

/// 玻璃后面（外扩折射距离）有没有变化；(sx, sy) 是相对屏幕左上角的坐标
fn shapes_touched(diff: &[bool], cw: i32, (sx, sy): (i32, i32), shapes: &[([f32; 4], f32)]) -> bool {
    if diff.is_empty() || cw <= 0 { return false; }
    let ch = diff.len() as i32 / cw;
    let c = 1 << CELL;
    shapes.iter().any(|(r, _)| {
        let (l, t) = (((sx + r[0] as i32) / c - 1).clamp(0, cw), ((sy + r[1] as i32) / c - 1).clamp(0, ch));
        let (e, b) = (((sx + (r[0] + r[2]) as i32) / c + 2).clamp(0, cw), ((sy + (r[1] + r[3]) as i32) / c + 2).clamp(0, ch));
        (t..b).any(|y| (l..e).any(|x| diff[(y * cw + x) as usize]))
    })
}

fn cell_touched(diff: &[bool], cw: i32, s: &Slot, (ox, oy): (i32, i32)) -> bool {
    shapes_touched(diff, cw, (s.x - ox, s.y - oy), &s.shapes)
}

/// DXGI 桌面复制：只用来检查哪些区域有画面变化，不触发系统的红/黄录屏边框
struct Dupl {
    dupl: IDXGIOutputDuplication,
    _dev: ID3D11Device,
    first: bool,
    dirty: Vec<RECT>,
    moves: Vec<DXGI_OUTDUPL_MOVE_RECT>,
}

impl Dupl {
    fn new(dev: &ID3D11Device, mon: isize) -> Result<Dupl> {
        unsafe {
            let dxgi: IDXGIDevice = dev.cast()?;
            let my_adp: IDXGIAdapter1 = dxgi.GetAdapter()?.cast()?;
            let my_luid = my_adp.GetDesc1()?.AdapterLuid;
            let fac: IDXGIFactory1 = my_adp.GetParent()?;
            let mut ai = 0;
            while let Ok(adp) = fac.EnumAdapters1(ai) {
                ai += 1;
                let mut oi = 0;
                while let Ok(out) = adp.EnumOutputs(oi) {
                    oi += 1;
                    if out.GetDesc()?.Monitor != HMONITOR(mon as _) { continue; }
                    let luid = adp.GetDesc1()?.AdapterLuid;
                    let cap_dev = if (luid.LowPart, luid.HighPart) == (my_luid.LowPart, my_luid.HighPart) {
                        dev.clone()
                    } else {
                        let mut d = None;
                        D3D11CreateDevice(Some(&adp.cast::<IDXGIAdapter>()?), D3D_DRIVER_TYPE_UNKNOWN, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION, Some(&mut d), None, None)?;
                        d.ok_or_else(windows::core::Error::empty)?
                    };
                    let dupl = out.cast::<IDXGIOutput1>()?.DuplicateOutput(&cap_dev)?;
                    return Ok(Dupl { dupl, _dev: cap_dev, first: true, dirty: vec![], moves: vec![] });
                }
            }
            Err(windows::core::Error::empty())
        }
    }

    fn poll(&mut self, cw: i32, ch: i32) -> std::result::Result<Option<Vec<bool>>, HRESULT> {
        struct Release<'a>(&'a IDXGIOutputDuplication);
        impl Drop for Release<'_> { fn drop(&mut self) { unsafe { let _ = self.0.ReleaseFrame(); } } }
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut res = None;
        if let Err(e) = unsafe { self.dupl.AcquireNextFrame(0, &mut info, &mut res) } {
            if e.code() == DXGI_ERROR_WAIT_TIMEOUT { return Ok(None); }
            return Err(e.code());
        }
        let _rel = Release(&self.dupl);
        drop(res);
        SEEN.fetch_add(1, Relaxed);
        if self.first {
            self.first = false;
            return Ok(Some(vec![true; (cw * ch) as usize]));
        }
        if info.LastPresentTime == 0 && info.TotalMetadataBufferSize == 0 {
            return Ok(None);
        }
        let mut diff = vec![false; (cw * ch) as usize];
        if info.TotalMetadataBufferSize == 0 {
            diff.fill(true);
            return Ok(Some(diff));
        }
        unsafe {
            let need_m = (info.TotalMetadataBufferSize as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()).max(1);
            if self.moves.len() < need_m { self.moves.resize(need_m, DXGI_OUTDUPL_MOVE_RECT::default()); }
            let mut mb = 0u32;
            if self.dupl.GetFrameMoveRects((self.moves.len() * size_of::<DXGI_OUTDUPL_MOVE_RECT>()) as u32, self.moves.as_mut_ptr(), &mut mb).is_ok() {
                for m in &self.moves[..mb as usize / size_of::<DXGI_OUTDUPL_MOVE_RECT>()] {
                    let (w, h) = (m.DestinationRect.right - m.DestinationRect.left, m.DestinationRect.bottom - m.DestinationRect.top);
                    mark_rect(&mut diff, cw, ch, RECT { left: m.SourcePoint.x, top: m.SourcePoint.y, right: m.SourcePoint.x + w, bottom: m.SourcePoint.y + h });
                    mark_rect(&mut diff, cw, ch, m.DestinationRect);
                }
            }
            let need_d = (info.TotalMetadataBufferSize as usize / size_of::<RECT>()).max(1);
            if self.dirty.len() < need_d { self.dirty.resize(need_d, RECT::default()); }
            let mut db = 0u32;
            if self.dupl.GetFrameDirtyRects((self.dirty.len() * size_of::<RECT>()) as u32, self.dirty.as_mut_ptr(), &mut db).is_ok() {
                for r in &self.dirty[..db as usize / size_of::<RECT>()] {
                    mark_rect(&mut diff, cw, ch, *r);
                }
            }
            if mb == 0 && db == 0 && info.LastPresentTime != 0 {
                diff.fill(true);
            }
        }
        Ok(Some(diff))
    }
}

/// 一块屏的监视状态：位置、网格大小、桌面复制与上一帧变更格子
struct Eye { r: RECT, cw: i32, dupl: Option<Dupl>, screen: Option<BackTex>, diff: Vec<bool>, retry_at: Option<Instant>, last_dirty: Instant }
impl Eye {
    fn new(mon: isize) -> Eye {
        let r = area_of(mon);
        let (cw, _) = cell_dim(r);
        Eye { r, cw, dupl: None, screen: None, diff: vec![], retry_at: None, last_dirty: Instant::now() }
    }
}
/// 玻璃的中心在哪块屏上
fn eye_of(q: &Slot) -> isize { unsafe { MonitorFromPoint(POINT { x: q.x + q.w / 2, y: q.y + q.h / 2 }, MONITOR_DEFAULTTONEAREST) }.0 as isize }
fn area_of(m: isize) -> RECT {
    let mut i = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { let _ = GetMonitorInfoW(HMONITOR(m as _), &mut i); }
    i.rcMonitor
}

/// 取景器：取屏幕上一块的画面，不含 KIN 里的窗口。每次约等一个显示帧
struct Finder { host: HWND, mag: HWND, kin: Vec<isize>, size: (i32, i32) }
thread_local! { static VIEW: std::cell::RefCell<(i32, i32, Vec<u8>)> = const { std::cell::RefCell::new((0, 0, vec![])) }; }
unsafe extern "system" fn view(_: HWND, src: *mut core::ffi::c_void, s: MAGIMAGEHEADER, _: *mut core::ffi::c_void, _: MAGIMAGEHEADER, _: RECT, _: RECT, _: windows::Win32::Graphics::Gdi::HRGN) -> windows::core::BOOL {
    if src.is_null() || s.stride < s.width * 4 { return false.into(); }
    VIEW.with(|v| {
        let v = &mut *v.borrow_mut();
        (v.0, v.1) = (s.width as i32, s.height as i32);
        v.2.clear();
        for y in 0..s.height as usize { v.2.extend_from_slice(std::slice::from_raw_parts((src as *const u8).add(s.offset as usize + y * s.stride as usize), s.width as usize * 4)); }
    });
    true.into()
}
impl Finder {
    fn new() -> Result<Finder> {
        unsafe {
            let hi: HINSTANCE = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?.into();
            MagInitialize().ok()?;
            // 从不显示的窗口，只用来承载放大镜控件
            let host = CreateWindowExW(WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT, crate::GLASS_CLASS, None, WS_POPUP, 0, 0, 8, 8, None, None, Some(hi), None)?;
            let mut f = Finder { host, mag: HWND::default(), kin: vec![0], size: (8, 8) };
            f.mag = CreateWindowExW(Default::default(), WC_MAGNIFIERW, None, WS_CHILD | WS_VISIBLE, 0, 0, 8, 8, Some(host), None, Some(hi), None)?;
            #[allow(deprecated)]
            MagSetImageScalingCallback(f.mag, Some(view)).ok()?;
            Ok(f)
        }
    }
    /// 结果在 VIEW 里；大小不符（正在切换分辨率）时返回 false
    fn take(&mut self, r: RECT) -> Result<bool> {
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        unsafe {
            let kin = KIN.lock().unwrap().clone();
            if kin != self.kin {
                let mut v: Vec<HWND> = kin.iter().map(|h| HWND(*h as _)).filter(|h| IsWindow(Some(*h)).as_bool()).collect();
                let set = |v: &mut Vec<HWND>| MagSetWindowFilterList(self.mag, MW_FILTERMODE_EXCLUDE, v.len() as i32, v.as_mut_ptr()).ok();
                // 屏多、面板多时名单太长，系统会拒绝；退一步只排除正显示着的，不能让整个液态玻璃停掉
                if set(&mut v).is_err() {
                    v.retain(|h| IsWindowVisible(*h).as_bool());
                    set(&mut v)?;
                    // 名单里没有隐藏的窗口，它们随时可能显示出来，下次重新设
                    self.kin = vec![0];
                } else { self.kin = kin; }
            }
            if self.size != (w, h) {
                for q in [self.host, self.mag] { let _ = SetWindowPos(q, None, 0, 0, w, h, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE); }
                self.size = (w, h);
            }
            VIEW.with(|v| v.borrow_mut().0 = 0);
            MagSetWindowSource(self.mag, r).ok()?;
            Ok(VIEW.with(|v| { let v = v.borrow(); (v.0, v.1) == (w, h) && v.2.len() == (w * h * 4) as usize }))
        }
    }
}
impl Drop for Finder { fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.host); let _ = MagUninitialize(); } } }

/// 一块玻璃上次取到的景。后面一直没有真的变化（只是我们自己在动，比如音乐条）就逐渐放慢取景
struct Seen { back: BackTex, r: RECT, px: Vec<u8>, at: Instant, wait: Duration, due: bool }
/// 突然取到的黑画面，持续这么久才当真
const DOUBT: Duration = Duration::from_millis(400);
/// 画面有一半以上是纯黑。放大镜接口偶尔会把窗口后面的内容取成黑的，直接显示出来就是闪一下
fn black(px: &[u8]) -> bool {
    let (mut n, mut k) = (0usize, 0usize);
    for p in px.chunks_exact(4).step_by(61) { n += 1; k += (p[0] < 4 && p[1] < 4 && p[2] < 4) as usize; }
    n > 0 && k * 2 >= n
}
/// 取景范围：玻璃外扩一圈，给模糊采样留余地；不超出所在的屏 b
fn reach(q: &Slot, b: &RECT, pad_x: i32) -> RECT {
    let f = |i: usize, far: bool| q.shapes.iter().map(move |(r, _)| if far { r[i] + r[i + 2] } else { r[i] });
    let m = 40.0;
    let lo = |v: f32, o: i32, ex: i32, (a, z): (i32, i32)| (o + (v - m) as i32 - ex).clamp(a, z);
    let hi = |v: f32, o: i32, ex: i32, (a, z): (i32, i32)| (o + (v + m) as i32 + ex).clamp(a, z);
    let (w, h) = ((b.left, b.right), (b.top, b.bottom));
    RECT { left: lo(f(0, false).fold(f32::MAX, f32::min), q.x, pad_x, w), top: lo(f(1, false).fold(f32::MAX, f32::min), q.y, 0, h), right: hi(f(0, true).fold(0.0, f32::max), q.x, pad_x, w), bottom: hi(f(1, true).fold(0.0, f32::max), q.y, 0, h) }
}
fn within(a: &RECT, b: &RECT) -> bool { a.left >= b.left && a.top >= b.top && a.right <= b.right && a.bottom <= b.bottom }

fn run(dev: &ID3D11Device, ev: isize, gen: usize) -> Result<()> {
    let none = windows::core::Error::empty;
    let alive = || CORE.lock().unwrap().as_ref().is_some_and(|c| c.gen == gen);
    unsafe {
        let ctx = dev.GetImmediateContext()?;
        let (v, p) = (compile(s!("vs"), s!("vs_4_0"))?, compile(s!("ps"), s!("ps_4_0"))?);
        let (mut vs, mut ps, mut sm, mut cb) = (None, None, None, None);
        dev.CreateVertexShader(&v, None, Some(&mut vs))?;
        dev.CreatePixelShader(&p, None, Some(&mut ps))?;
        dev.CreateSamplerState(&D3D11_SAMPLER_DESC { Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR, AddressU: D3D11_TEXTURE_ADDRESS_CLAMP, AddressV: D3D11_TEXTURE_ADDRESS_CLAMP, AddressW: D3D11_TEXTURE_ADDRESS_CLAMP, MaxLOD: f32::MAX, ..Default::default() }, Some(&mut sm))?;
        dev.CreateBuffer(&D3D11_BUFFER_DESC { ByteWidth: size_of::<Consts>() as u32, Usage: D3D11_USAGE_DEFAULT, BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32, ..Default::default() }, None, Some(&mut cb))?;
        let cb = cb.ok_or_else(none)?;
        ctx.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ctx.VSSetShader(vs.as_ref(), None);
        ctx.PSSetShader(ps.as_ref(), None);
        ctx.PSSetSamplers(0, Some(&[sm]));
        ctx.PSSetConstantBuffers(0, Some(&[Some(cb.clone())]));

        let mut eyes: HashMap<isize, Eye> = HashMap::new();
        let mut find: Option<Finder> = None;
        let mut seen: HashMap<usize, Seen> = HashMap::new();
        let mut sizes: HashMap<usize, (u32, u32)> = HashMap::new();
        // 正在怀疑取坏了的玻璃：从何时开始
        let mut doubt: HashMap<usize, Instant> = HashMap::new();
        let (mut idle, mut drawn) = (Instant::now(), Instant::now() - Duration::from_secs(1));
        let mut retry_first_frame = false;
        let mut fallback_poll = Instant::now();
        loop {
            // 有推迟的取景就按时醒来；取景器是窗口，消息要及时处理，否则会拖住系统广播
            let nap = seen.values().filter(|s| s.due).map(|s| s.wait.saturating_sub(s.at.elapsed()).as_millis() as u32 + 1).min().unwrap_or(if eyes.is_empty() { INFINITE } else { 1000 });
            let nap = if doubt.is_empty() { nap } else { nap.min(10) };
            let nap = if !eyes.is_empty() {
                if eyes.values().any(|e| e.dupl.is_some()) {
                    let active = eyes.values().any(|e| e.last_dirty.elapsed() < Duration::from_millis(300));
                    nap.min(if active { 8 } else { 20 })
                } else {
                    nap.min(100)
                }
            } else { nap };
            // 首次取景失败时还没有 Seen 来安排重试。静止桌面可能一直没有新帧。
            let nap = if retry_first_frame { nap.min(80) } else { nap };
            retry_first_frame = false;
            MsgWaitForMultipleObjects(Some(&[HANDLE(ev as _)]), false, nap, QS_ALLINPUT);
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() { DispatchMessageW(&m); }
            if !alive() { return Ok(()); }
            let gap = drawn.elapsed();
            if gap < Duration::from_millis(8) { crate::sys::sleep_ms((8 - gap.as_millis() as u32).max(1)); }

            let live: Vec<Slot> = {
                let mut v = SLOTS.lock().unwrap();
                let out = v.iter().filter(|s| s.on && s.w > 0 && s.h > 0 && s.shapes.iter().any(|r| r.0[2] > 1.0 && r.0[3] > 1.0)).cloned().collect();
                v.iter_mut().for_each(|s| s.dirty = false);
                sizes.retain(|k, _| v.iter().any(|s| s.id == *k));
                seen.retain(|k, _| v.iter().any(|s| s.id == *k && s.on));
                doubt.retain(|k, _| v.iter().any(|s| s.id == *k && s.on));
                out
            };
            if live.is_empty() {
                // 全屏、Dock 隐藏时：两秒后停掉捕获
                if idle.elapsed() > Duration::from_secs(2) { eyes.clear(); find = None; seen.clear(); }
                continue;
            }
            idle = Instant::now();

            // 只看有玻璃的屏
            let at: Vec<isize> = live.iter().map(eye_of).collect();
            eyes.retain(|m, _| at.contains(m));
            for m in &at {
                let e = eyes.entry(*m).or_insert_with(|| Eye::new(*m));
                e.diff.clear();
            }
            #[cfg(feature = "shot")]
            for e in eyes.values_mut().filter(|e| e.screen.is_none() && std::env::var_os("DESKGLAZE_WALL").is_some()) {
                // 自检用指定的图片代替真实屏幕
                let (w, h) = (e.r.right - e.r.left, e.r.bottom - e.r.top);
                if let Some(px) = crate::wall::picture(w, h) {
                    let sc = BackTex::new(dev, w as u32, h as u32)?;
                    ctx.UpdateSubresource(&sc.tex, 0, None, px.as_ptr() as _, w as u32 * 4, 0);
                    ctx.GenerateMips(&sc.srv);
                    let (_, ch) = cell_dim(e.r);
                    e.diff = vec![true; (e.cw * ch) as usize];
                    e.screen = Some(sc);
                }
            }
            let fake = cfg!(feature = "shot") && std::env::var_os("DESKGLAZE_WALL").is_some();
            let poll_fallback = fallback_poll.elapsed() >= Duration::from_millis(120);
            if poll_fallback { fallback_poll = Instant::now(); }
            for (m, e) in eyes.iter_mut().filter(|_| !fake) {
                if e.dupl.is_none() && e.retry_at.is_none_or(|t| Instant::now() >= t) {
                    match Dupl::new(dev, *m) {
                        Ok(d) => { e.dupl = Some(d); e.retry_at = None; }
                        Err(_) => { e.retry_at = Some(Instant::now() + Duration::from_secs(2)); }
                    }
                }
                let (_, ch) = cell_dim(e.r);
                if let Some(d) = &mut e.dupl {
                    match d.poll(e.cw, ch) {
                        Ok(Some(diff)) => { e.diff = diff; e.last_dirty = Instant::now(); }
                        Ok(None) => {}
                        Err(_) => { e.dupl = None; e.retry_at = Some(Instant::now() + Duration::from_millis(80)); }
                    }
                } else if poll_fallback {
                    // 桌面复制暂时不可用时温和轮询取景，不退回会触发系统红框的 WGC
                    e.diff = vec![true; (e.cw * ch) as usize];
                }
            }
            let mut fresh: Vec<usize> = vec![];
            if !fake {
                if find.is_none() { find = Some(Finder::new()?); }
                let fi = find.as_mut().unwrap();
                for (q, m) in live.iter().zip(&at) {
                    let e = &eyes[m];
                    if e.dupl.is_none() && e.retry_at.is_none() && e.diff.is_empty() { continue; }
                    let need = reach(q, &e.r, 0);
                    if need.right <= need.left || need.bottom <= need.top { continue; }
                    let touched = !e.diff.is_empty() && cell_touched(&e.diff, e.cw, q, (e.r.left, e.r.top));
                    let old = seen.get_mut(&q.id).filter(|s| within(&need, &s.r));
                    let (r, wait) = match old {
                        Some(s) => {
                            s.due |= touched;
                            if !s.due || s.at.elapsed() < s.wait { continue; }
                            (s.r, s.wait)
                        }
                        None => (reach(q, &e.r, 48), Duration::ZERO),
                    };
                    let ok = fi.take(r)?;
                    if ok && VIEW.with(|v| black(&v.borrow().2)) && !seen.get(&q.id).is_some_and(|s| black(&s.px)) {
                        if doubt.entry(q.id).or_insert_with(Instant::now).elapsed() < DOUBT {
                            // 留着上一帧，马上再取；新面板还没有上一帧，就先不画玻璃
                            if let Some(s) = seen.get_mut(&q.id) { (s.at, s.wait, s.due) = (Instant::now(), Duration::from_millis(10), true); }
                            continue;
                        }
                    }
                    if ok { doubt.remove(&q.id); }
                    if !ok && q.first_frame.pending { retry_first_frame = true; }
                    let same = !ok || VIEW.with(|v| seen.get(&q.id).is_some_and(|s| s.r == r && s.px == v.borrow().2));
                    if same {
                        let wait = (wait * 2).clamp(Duration::from_millis(12), Duration::from_millis(100));
                        if let Some(s) = seen.get_mut(&q.id) { (s.at, s.wait, s.due) = (Instant::now(), wait, !ok); }
                        continue;
                    }
                    // 每块玻璃只存自己附近的一小片，不占整屏的显存
                    let (w, h) = ((r.right - r.left) as u32, (r.bottom - r.top) as u32);
                    let (back, mut px) = match seen.remove(&q.id) { Some(s) if (s.back.w, s.back.h) == (w, h) => (s.back, s.px), _ => (BackTex::new(dev, w, h)?, vec![]) };
                    VIEW.with(|v| std::mem::swap(&mut px, &mut v.borrow_mut().2));
                    ctx.UpdateSubresource(&back.tex, 0, None, px.as_ptr() as _, w * 4, 0);
                    ctx.GenerateMips(&back.srv);
                    seen.insert(q.id, Seen { back, r, px, at: Instant::now(), wait: Duration::ZERO, due: false });
                    fresh.push(q.id);
                }
            }

            for (q, m) in live.iter().zip(&at) {
                let e = &eyes[m];
                let (back, ox, oy) = match seen.get(&q.id) {
                    Some(s) if !q.first_frame.pending || within(&reach(q, &e.r, 0), &s.r) => (&s.back, s.r.left, s.r.top),
                    None if fake => {
                        let Some(sc) = &e.screen else { continue };
                        (sc, e.r.left, e.r.top)
                    }
                    _ => continue,
                };
                if !q.first_frame.pending && !q.dirty && sizes.contains_key(&q.id) && !fresh.contains(&q.id)
                    && !(fake && !e.diff.is_empty() && cell_touched(&e.diff, e.cw, q, (e.r.left, e.r.top))) {
                    continue;
                }
                let size = (q.w as u32, q.h as u32);
                let chain = &q.chain.0;
                if sizes.get(&q.id) != Some(&size) {
                    ctx.OMSetRenderTargets(None, None);
                    ctx.Flush();
                    chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
                    sizes.insert(q.id, size);
                }
                let buf: ID3D11Texture2D = chain.GetBuffer(0)?;
                let mut rtv = None;
                dev.CreateRenderTargetView(&buf, None, Some(&mut rtv))?;
                let rtv = rtv.ok_or_else(none)?;
                ctx.ClearRenderTargetView(&rtv, &[0.0; 4]);
                ctx.OMSetRenderTargets(Some(&[Some(rtv)]), None);
                ctx.PSSetShaderResources(0, Some(&[Some(back.srv.clone())]));
                let mut rs = None;
                dev.CreateRasterizerState(&D3D11_RASTERIZER_DESC { FillMode: D3D11_FILL_SOLID, CullMode: D3D11_CULL_NONE, ScissorEnable: true.into(), DepthClipEnable: true.into(), ..Default::default() }, Some(&mut rs))?;
                ctx.RSSetState(rs.as_ref());
                ctx.RSSetViewports(Some(&[D3D11_VIEWPORT { Width: size.0 as f32, Height: size.1 as f32, MaxDepth: 1.0, ..Default::default() }]));
                for (r, rad) in &q.shapes {
                    if r[2] <= 1.0 || r[3] <= 1.0 { continue; }
                    let short = r[2].min(r[3]);
                    let band = (short * 0.42).min(26.0 * q.scale).max(2.0);
                    let c = Consts { rect: *r, off: [(q.x - ox) as f32, (q.y - oy) as f32], tex: [back.w as f32, back.h as f32], rad: rad.min(short / 2.0), band, push: band * 1.7, lod: q.blur * 3.6 };
                    ctx.UpdateSubresource(&cb, 0, None, &c as *const _ as _, 0, 0);
                    ctx.RSSetScissorRects(Some(&[RECT { left: r[0] as i32 - 1, top: r[1] as i32 - 1, right: (r[0] + r[2]) as i32 + 2, bottom: (r[1] + r[3]) as i32 + 2 }]));
                    ctx.Draw(3, 0);
                }
                #[cfg(feature = "shot")]
                grab(dev, &ctx, &buf, q.id);
                ctx.OMSetRenderTargets(None, None);
                chain.Present(0, DXGI_PRESENT(0)).ok()?;
                if q.first_frame.pending {
                    let note = SLOTS.lock().unwrap().iter_mut().find(|s| s.id == q.id && s.on)
                        .and_then(|s| s.first_frame.presented(s.dirty));
                    if let (Some(note), Some(c)) = (note, CORE.lock().unwrap().as_ref().filter(|c| c.gen == gen)) {
                        let _ = PostMessageW(Some(HWND(c.ui as _)), crate::WM_NOTE, WPARAM(note), LPARAM(0));
                    }
                }
                DREW.fetch_add(1, Relaxed);
            }
            drawn = Instant::now();
        }
    }
}

#[cfg(feature = "shot")]
unsafe fn grab(dev: &ID3D11Device, ctx: &ID3D11DeviceContext, src: &ID3D11Texture2D, id: usize) {
    let mut g = GRAB.lock().unwrap();
    if g.as_ref().is_none_or(|x| x.0 != id) { return; }
    let (_, tx) = g.take().unwrap();
    let mut d = D3D11_TEXTURE2D_DESC::default();
    src.GetDesc(&mut d);
    (d.BindFlags, d.MiscFlags, d.Usage, d.CPUAccessFlags) = (0, 0, D3D11_USAGE_STAGING, D3D11_CPU_ACCESS_READ.0 as u32);
    let mut t = None;
    if dev.CreateTexture2D(&d, None, Some(&mut t)).is_err() { return; }
    let Some(t) = t else { return };
    ctx.CopyResource(&t, src);
    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
    if ctx.Map(&t, 0, D3D11_MAP_READ, 0, Some(&mut m)).is_err() { return; }
    let mut o = vec![];
    for y in 0..d.Height as usize { o.extend_from_slice(std::slice::from_raw_parts((m.pData as *const u8).add(y * m.RowPitch as usize), d.Width as usize * 4)); }
    ctx.Unmap(&t, 0);
    let _ = tx.send((d.Width, d.Height, o));
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn first_frame_waits_for_current_layout_and_notifies_once() {
        let mut frame = FirstFrame::default();
        frame.resize();
        assert!(!frame.pending);
        frame.notify = Some(crate::NOTE_INFO);
        frame.resize();
        assert_eq!(frame.presented(true), None);
        assert!(frame.pending);
        assert_eq!(frame.presented(false), Some(crate::NOTE_INFO));
        assert!(!frame.pending);
        assert_eq!(frame.presented(false), None);
        frame.resize();
        assert!(frame.pending);
    }
    #[test]
    fn once_waits_for_the_first_frame_only() {
        let mut frame = FirstFrame { notify: Some(crate::NOTE_GLASS), once: true, ..Default::default() };
        frame.resize();
        assert_eq!(frame.presented(false), Some(crate::NOTE_GLASS));
        frame.resize();
        assert!(!frame.pending);
    }
    #[test]
    fn spots_black_frames() {
        let fill = |c: u8, n: usize| [c, c, c, 255].repeat(n);
        assert!(black(&fill(0, 20_000)) && !black(&fill(255, 20_000)) && !black(&[]));
        // 深色主题不是纯黑；边上露出一点别的内容仍算黑
        assert!(!black(&fill(18, 20_000)));
        assert!(black(&[fill(240, 5_000), fill(0, 15_000)].concat()) && !black(&[fill(240, 15_000), fill(0, 5_000)].concat()));
    }
    #[test]
    fn dirty_rects_touch_slot() {
        let mut diff = vec![false; 10 * 8];
        mark_rect(&mut diff, 10, 8, RECT { left: 32, top: 48, right: 64, bottom: 64 });
        assert!(diff[3 * 10 + 2] && diff[3 * 10 + 3] && !diff[0]);
        assert!(shapes_touched(&diff, 10, (16, 48), &[([0.0, 0.0, 40.0, 32.0], 8.0)]));
        assert!(!shapes_touched(&diff, 10, (0, 0), &[([120.0, 0.0, 40.0, 32.0], 8.0)]));
    }
}
