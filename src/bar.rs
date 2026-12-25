//! 顶栏
use crate::app::App;
use crate::dock::K;
use crate::gfx::*;
use crate::popup::*;
use crate::tasks;
use crate::*;
use std::cell::RefCell;
use std::collections::HashMap;
use windows::Win32::Graphics::Direct2D::ID2D1Bitmap;

#[derive(Clone, Debug, PartialEq)]
pub enum Hit { Logo, User, App, Edit, Window, Native(usize), Tray(isize, u32), More, Ime, Desk, Control, Clock, Bell, Gap, Start, /** Dock 条目的键 */ Task(String), /** 单个窗口 */ Win(isize) }

/// 正按着的任务按钮或托盘图标：松开才算点击，移动超过几像素算拖动
pub struct Hold { hit: Hit, b: u8, x: f32, pub on: bool }

/// 系统状态，所有屏的顶栏共用
pub struct Status { pub net: sys::Net, pub battery: Option<(u8, bool)>, pub desks: (usize, usize), pub vol: Option<(f32, bool)>, pub ime: String }
impl Default for Status { fn default() -> Status { Status { net: sys::Net::Off, battery: None, desks: (1, 0), vol: None, ime: String::new() } } }

pub struct Bar {
    pub surf: Surface,
    pub hits: Vec<(R, Hit)>,
    pub hover: Option<Hit>,
    /// 音乐动画的位置
    pub eq: Option<R>,
    /// 前台窗口最大化时的变色方式与颜色
    pub over: Option<(u8, u32)>,
    /// 实际文字颜色：0 跟随主题 1 浅色 2 深色
    pub ink: u8,
    minute: u16,
    pub hold: Option<Hold>,
    /// 鼠标正停在哪个托盘图标上
    pub on_tray: Option<(isize, u32)>,
    /// 顶栏有自己的底色，不是只有文字浮在壁纸上
    pub plate: bool,
    /// 自动隐藏时已经收起
    pub tucked: bool,
    pub tray: RefCell<HashMap<u64, Option<ID2D1Bitmap>>>,
}

impl Bar {
    pub fn new(g: &Gfx, scale: f32) -> windows::core::Result<Bar> {
        Ok(Bar {
            surf: Surface::new(g, SURF_CLASS, false, scale)?, hits: vec![], hover: None, eq: None, over: None, ink: 0, minute: 99, hold: None, on_tray: None, plate: false, tucked: false, tray: Default::default(),
        })
    }
    pub fn minute_changed(&mut self) -> bool {
        let m = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wMinute;
        std::mem::replace(&mut self.minute, m) != m
    }
    pub fn rect(&self, h: &Hit) -> R { self.hits.iter().find(|x| x.1 == *h).map(|x| x.0).unwrap_or_default() }
}

pub const WEEK: [&str; 7] = ["周日", "周一", "周二", "周三", "周四", "周五", "周六"];

/// 传统 Win32 程序的菜单栏：(序号, 文字)
pub fn native_menu(h: isize) -> Vec<(usize, String)> {
    unsafe {
        let m = GetMenu(tasks::hw(h));
        let n = GetMenuItemCount(Some(m));
        if m.0.is_null() || !(1..=14).contains(&n) { return vec![]; }
        (0..n).filter_map(|i| {
            let mut b = [0u16; 64];
            let k = GetMenuStringW(m, i as u32, Some(&mut b), MF_BYPOSITION);
            let s = clean(&String::from_utf16_lossy(&b[..k.max(0) as usize]));
            (!s.is_empty() && !GetSubMenu(m, i).0.is_null()).then_some((i as usize, s))
        }).collect()
    }
}

/// 去掉 & 加速键标记及「(F)」后缀
pub fn clean(s: &str) -> String {
    let mut t = s.split('\t').next().unwrap_or("").to_string();
    if let Some(p) = t.find("(&") {
        if let Some(e) = t[p..].find(')') { t.replace_range(p..p + e + 1, ""); }
    }
    t.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&").trim().to_string()
}

pub fn wifi_glyph(n: sys::Net) -> u32 { match n { sys::Net::Off => 0xEB55, sys::Net::Wifi => 0xE701, sys::Net::Wired => 0xE839 } }
pub fn vol_glyph(v: Option<(f32, bool)>) -> u32 {
    match v {
        None | Some((_, true)) => 0xE74F,
        Some((v, _)) if v <= 0.005 => 0xE992,
        Some((v, _)) if v < 0.34 => 0xE993,
        Some((v, _)) if v < 0.67 => 0xE994,
        _ => 0xE995,
    }
}

/// 顶栏上的一小块：宽度、点击目标、画法
struct Piece { w: f32, hit: Hit, d: D }
enum D { Logo, User, Start, Task(usize), Win(usize, isize), Line, Clock(String, String), Text(String, bool, Al), Status, Desks, Tray(usize), Glyph(u32), Bell(usize), Gap }

/// 三个区域各自的起点与放得下的块。右侧优先，中间其次，左侧用剩余空间；返回 [(起点, 起始下标, 结束下标); 3]
fn arrange(w: [&[f32]; 3], x0: f32, x1: f32) -> [(f32, usize, usize); 3] {
    let total = x1 - x0;
    // 右侧放不下时从最左边的块开始舍弃
    let (mut rs, mut rw) = (w[2].len(), 0.0);
    while rs > 0 && rw + w[2][rs - 1] <= total * 0.75 { rs -= 1; rw += w[2][rs]; }
    let r0 = x1 - rw;
    let (mut ce, mut cw) = (0, 0.0);
    while ce < w[1].len() && cw + w[1][ce] <= r0 - x0 { cw += w[1][ce]; ce += 1; }
    // 中间区域尽量居中，被右侧挤到时左移
    let c0 = (x0 + (total - cw) / 2.0).min(r0 - cw).max(x0);
    let limit = if ce > 0 { c0 } else { r0 };
    let (mut le, mut lw) = (0, 0.0);
    while le < w[0].len() && x0 + lw + w[0][le] <= limit { lw += w[0][le]; le += 1; }
    [(x0, 0, le), (c0, 0, ce), (r0, rs, w[2].len())]
}

impl App {
    fn pieces(&self, m: &str, tray: &[tray::Icon]) -> Vec<Piece> {
        let (g, st, c) = (&self.g, &self.st, &self.cfg);
        let f = c.bar_font;
        let text = |s: String, bold: bool, max: f32, hit: Hit| { let bold = bold || c.bar_bold; Piece { w: g.width(&s, f, bold).min(max) + 21.0, hit, d: D::Text(s, bold, Al::L) } };
        match m {
            "logo" => vec![Piece { w: 36.0, hit: Hit::Logo, d: D::Logo }],
            "user" => {
                let n = if c.bar_user == 1 { 0.0 } else { g.width(&crate::user::get().0, f, c.bar_bold).min(160.0) + 2.0 };
                let p = if c.bar_user == 2 { 0.0 } else { (c.bar_h - 10.0).min(24.0) };
                vec![Piece { w: n + p + if n > 0.0 && p > 0.0 { 22.0 } else { 14.0 }, hit: Hit::User, d: D::User }]
            }
            "app" => vec![text(self.active().map(|a| self.name_of(a)).unwrap_or("桌面".into()), true, 260.0, Hit::App)],
            "menu" => {
                let Some(a) = self.active() else { return vec![] };
                let v = native_menu(a.hwnd);
                if v.is_empty() { return vec![text("编辑".into(), false, 260.0, Hit::Edit), text("窗口".into(), false, 260.0, Hit::Window)]; }
                v.into_iter().map(|(i, s)| text(s, false, 260.0, Hit::Native(i))).collect()
            }
            // 应用只能查到一个图标位置，托盘只放在主位
            "tray" if self.away() => vec![],
            "tray" => {
                let (show, rest) = c.tray_split(tray);
                let mut v: Vec<Piece> = show.iter().rev().map(|&k| { let i = &tray[k]; Piece { w: c.bar_icon + 12.0, hit: Hit::Tray(i.hwnd, i.uid), d: D::Tray(k) } }).collect();
                if !rest.is_empty() { v.insert(0, Piece { w: 24.0, hit: Hit::More, d: D::Glyph(0xE70D) }); }
                v
            }
            "desks" if st.desks.0 > 1 => vec![Piece { w: st.desks.0.min(9) as f32 * 11.0 + 12.0, hit: Hit::Desk, d: D::Desks }],
            "ime" if !st.ime.is_empty() => vec![Piece { w: g.width(&st.ime, f - 1.0, true).max(12.0) + 16.0, hit: Hit::Ime, d: D::Text(st.ime.clone(), true, Al::C) }],
            "status" => {
                let n = c.st_net as u8 as f32 + c.st_volume as u8 as f32 + c.st_control as u8 as f32;
                let bat = st.battery.filter(|_| c.st_battery).map(|p| 40.0 + if c.st_percent { g.width(&format!("{}%", p.0), f - 1.0, false) + 6.0 } else { 0.0 }).unwrap_or(0.0);
                if n + bat == 0.0 { vec![] } else { vec![Piece { w: n * (c.bar_icon + 11.0) + bat + 6.0, hit: Hit::Control, d: D::Status }] }
            }
            "notif" => vec![Piece { w: c.bar_icon + 13.0, hit: Hit::Bell, d: D::Bell(notify::LIST.lock().unwrap().len()) }],
            "start" => vec![Piece { w: c.bar_h + 2.0, hit: Hit::Start, d: D::Start }],
            // 按窗口列出：左边是固定的启动图标（位置不变），右边每个窗口一个等宽按钮
            "tasks" if c.listing() => {
                let q = (c.bar_h - 4.0).clamp(26.0, 38.0);
                let mut v: Vec<Piece> = self.dock.items.iter().enumerate().filter(|i| i.1.k == K::App && i.1.pinned).map(|(i, it)| Piece { w: q, hit: Hit::Task(it.key.clone()), d: D::Task(i) }).collect();
                let wins: Vec<(usize, isize)> = self.win_order.iter().filter_map(|h| self.dock.items.iter().position(|i| i.wins.contains(h)).map(|i| (i, *h))).collect();
                if wins.is_empty() { return v; }
                let room = (self.screen.right - self.screen.left) as f32 / self.scale * 0.58 - v.len() as f32 * q;
                if !v.is_empty() { v.push(Piece { w: 11.0, hit: Hit::Gap, d: D::Line }); }
                let w = (room / wins.len() as f32).clamp(c.bar_h, 168.0);
                v.extend(wins.into_iter().map(|(i, h)| Piece { w, hit: Hit::Win(h), d: D::Win(i, h) }));
                v
            }
            "tasks" => {
                let v: Vec<usize> = (0..self.dock.items.len()).filter(|&i| self.dock.items[i].k == K::App).collect();
                let room = (self.screen.right - self.screen.left) as f32 / self.scale * 0.5 / v.len().max(1) as f32;
                v.into_iter().map(|i| Piece { w: c.bar_h.min(room.max(26.0)), hit: Hit::Task(self.dock.items[i].key.clone()), d: D::Task(i) }).collect()
            }
            // 够高时分两行：时间在上，日期在下
            "clock" if c.bar_h >= 40.0 && c.clock.contains("  ") => {
                let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                let (d, h) = c.clock.split_once("  ").unwrap();
                let (d, h) = (crate::config::fmt_time(d.trim(), &t), crate::config::fmt_time(h.trim(), &t));
                vec![Piece { w: g.width(&d, f - 1.0, false).max(g.width(&h, f - 1.0, false)) + 22.0, hit: Hit::Clock, d: D::Clock(h, d) }]
            }
            "clock" => {
                let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
                vec![text(crate::config::fmt_time(&c.clock, &t), false, 500.0, Hit::Clock)]
            }
            _ => vec![],
        }
    }

    pub fn draw_bar(&mut self) {
        if self.full { return; }
        if !self.cfg.bar_on() {
            if self.bar.surf.shown.get() { self.bar.surf.show(false); }
            if !self.away() { *tray::BAR.lock().unwrap() = None; }
            self.bar.hits.clear();
            self.bar.eq = None;
            return;
        }
        // 收起时保留各模块的位置：快捷键打开的面板仍要对准它们
        if self.bar.tucked {
            if self.bar.surf.shown.get() { self.bar.surf.show(false); }
            return;
        }
        let c = self.cfg.o;
        let s = self.scale;
        let (sw, h) = ((self.screen.right - self.screen.left) as f32 / s, c.bar_total());
        let top = if c.low() { self.screen.bottom - (h * s).round() as i32 } else { self.screen.top };
        self.bar.surf.place(self.screen.left, top, self.screen.right - self.screen.left, (h * s).round() as i32);
        // 不贴边或不满宽时是悬浮条
        let pw = sw * c.bar_w / 100.0 - 2.0 * c.bar_gap;
        let plate = R::new((sw - pw) / 2.0, c.bar_gap, pw, c.bar_h);
        let float = c.bar_gap > 0.0 || c.bar_w < 100.0;
        let rad = c.bar_radius.min(c.bar_h / 2.0);
        let mut look = c.bar_look();
        // 液态玻璃的顶栏与 macOS 一样只有壁纸和文字，没有底板
        if c.bar_style == 0 && look.0 == crate::config::LIQUID && !float { look = (crate::config::CLEAR, 0.0); }
        let over = self.bar.over;
        if over.is_some_and(|o| o.0 == 1) { look = (crate::config::FROST, 0.82); }
        let solid = match over { Some((2, k)) => Some(k), Some((3, _)) => Some(0), _ => None };
        let was = (self.bar.plate, self.bar.ink);
        self.bar.plate = solid.is_some() || look.0 != crate::config::CLEAR || look.1 > 0.25;
        let see = look.0 != crate::config::SOLID && look.1 <= 0.5;
        self.bar.ink = match (c.bar_ink, solid) {
            (0, Some(k)) => if crate::wall::lum((k & 255) as f32, (k >> 8 & 255) as f32, (k >> 16) as f32) > 150.0 { 2 } else { 1 },
            (0, None) if see => crate::wall::get().map(|w| if (if c.low() { w.bot } else { w.top }) > 0.62 { 2 } else { 1 }).unwrap_or(0),
            (k, _) => k,
        };
        self.bar.surf.liquid.set(look.0 == crate::config::LIQUID);
        self.bar.surf.glass((look.0 < crate::config::CLEAR && solid.is_none()).then_some(plate), rad, c.blur);

        // 只在取快照时占锁：绘制可能被显示系统拖住（如睡眠唤醒），占着锁会堵死托盘线程，进而卡住所有应用
        let mut tray = tray::snap(|rev| self.bar.tray.borrow().contains_key(&rev));
        {
            // 图标位图按版本号缓存，旧的丢弃
            let mut m = self.bar.tray.borrow_mut();
            m.retain(|r, _| tray.iter().any(|i| i.rev == *r));
            for i in tray.iter() {
                if let Some((n, px)) = &i.px { m.entry(i.rev).or_insert_with(|| self.g.bitmap(*n, px)); }
            }
        }
        let mut zones: [Vec<Piece>; 3] = std::array::from_fn(|z| self.cfg.zones[z].iter().flat_map(|m| self.pieces(crate::config::MODS[*m as usize].0, &tray)).collect());
        // 灵动岛占据正中，原本居中的模块移到右侧最前面
        let gap = self.island_gap();
        if gap > 0.0 {
            let mid = std::mem::replace(&mut zones[1], vec![Piece { w: gap, hit: Hit::Gap, d: D::Gap }]);
            zones[2].splice(0..0, mid);
        }
        let pics = ["#logo", "#apps", "#control", "#bell"].map(|k| self.builtin(k));
        let tk = tray::TASKS.lock().unwrap().clone();
        let eq = None;
        let away = self.away();
        let ws: [Vec<f32>; 3] = std::array::from_fn(|z| zones[z].iter().map(|p| p.w).collect());
        let pad = 8.0 + rad * 0.3;
        let pos = arrange([&ws[0], &ws[1], &ws[2]], plate.x + pad, plate.x + plate.w - pad);
        for i in &mut tray { i.rect = RECT::default(); }

        let mut hits: Vec<(R, Hit)> = vec![];
        let (b, st, g) = (&self.bar, &self.st, &self.g);
        let (f, y, bh) = (c.bar_font, plate.y, plate.h);
        let mid = y + bh / 2.0;
        g.ink.set(b.ink);
        b.surf.draw(g, |g| {
            if let Some(k) = solid { g.fill(plate, rad, rgba(k, 1.0)); }
            else if float || rad > 0.0 { g.plate(plate, rad, look); } else {
                // 底色跟着文字走：深色壁纸上是深底白字，不会发灰
                let t = g.tint(look.0, look.1);
                g.fill(plate, 0.0, match b.ink { _ if g.pal > 0 && look.0 != crate::config::CLEAR => t, 1 if see => rgba(0x1E1E20, t.a), 2 if see => rgba(0xF6F6F8, t.a), _ => t });
                if look.0 == crate::config::CLEAR { g.fade(plate, if g.lit() { rgba(0, 0.20) } else { rgba(0xFFFFFF, 0.22) }, c.low()); }
                else { g.fill(R::new(0.0, if c.low() { y } else { y + bh - 0.6 }, sw, 0.6), 0.0, g.line()); }
            }
            let fg = g.fg();
            // 分组胶囊：每个区域一块，或每个模块一块
            let pill = |x: f32, w: f32| if w > 4.0 { g.fill(R::new(x, y + 2.0, w, bh - 4.0), (bh - 4.0) / 2.0, if g.lit() { rgba(0x1E1E20, 0.46) } else { rgba(0xFFFFFF, 0.58) }); };
            for (z, (mut x, from, to)) in pos.into_iter().enumerate() {
                let v = &zones[z][from..to];
                let solo = |p: &Piece| matches!(p.d, D::Gap | D::Line | D::Win(..));
                if c.bar_pill == 1 && !v.is_empty() && !v.iter().any(|p| matches!(p.d, D::Gap)) { pill(x, v.iter().map(|p| p.w).sum()); }
                if c.bar_pill == 2 {
                    // 连着的任务图标、托盘图标算一块
                    let kind = |p: &Piece| match p.d { D::Task(_) => 1, D::Tray(_) => 2, _ => 0 };
                    let (mut k, mut px) = (0, x);
                    while k < v.len() {
                        let mut n = 1;
                        while kind(&v[k]) != 0 && k + n < v.len() && kind(&v[k + n]) == kind(&v[k]) { n += 1; }
                        let w: f32 = v[k..k + n].iter().map(|p| p.w).sum();
                        if !solo(&v[k]) { pill(px + 1.5, w - 3.0); }
                        px += w;
                        k += n;
                    }
                }
                for p in &zones[z][from..to] {
                    let r = R::new(x, y, p.w, bh);
                    if let D::Line = p.d { g.fill(R::new(x + 5.0, y + bh * 0.24, 1.0, bh * 0.52), 0.0, g.line()); x += p.w; continue; }
                    if b.hover.as_ref() == Some(&p.hit) { g.fill(R::new(r.x, y + 3.0, r.w, bh - 6.0), 5.0f32.max(rad - 3.0), g.hover()); }
                    match &p.d {
                        D::Gap | D::Line => { x += p.w; continue; }
                        D::Logo => match &pics[0] { Some(b) => { let n = bh.min(22.0) - 2.0; g.image(b, R::new(x + 18.0 - n / 2.0, mid - n / 2.0, n, n), 1.0) } None => logo(g, c.logo, x + 18.0, mid, fg, 1.0) },
                        D::User => {
                            let (name, pic) = crate::user::get();
                            let mut x = x + 7.0;
                            if c.bar_user != 2 {
                                let n = (bh - 10.0).min(24.0);
                                let q = R::new(x, mid - n / 2.0, n, n);
                                match Some(pic).filter(|p| !p.is_empty()).and_then(|p| self.icons.custom(p)) {
                                    Some(b) => g.image_round(&b, q, n / 2.0),
                                    None => { g.fill(q, n / 2.0, g.track()); g.glyph(0xE77B, q, n * 0.56, fg); }
                                }
                                x += n + 7.0;
                            }
                            if c.bar_user != 1 { g.text(name, R::new(x, y, r.x + p.w - 4.0 - x, bh), f, c.bar_bold, Al::L, fg); }
                        }
                        D::Start => {
                            let n = (bh - 16.0).clamp(16.0, 30.0);
                            match &pics[1] { Some(b) => g.image(b, R::new(x + (p.w - n) / 2.0, mid - n / 2.0, n, n), 1.0), None => logo(g, c.logo, x + p.w / 2.0, mid, g.accent, n / 15.0) }
                        }
                        D::Clock(a, d) => for (i, s) in [a, d].into_iter().enumerate() { g.text(s, R::new(x, mid - 17.0 + i as f32 * 17.0, p.w - 11.0, 17.0), f - 1.0, false, Al::R, fg); },
                        D::Task(i) => {
                            let it = &self.dock.items[*i];
                            // 按窗口列出时，这里只是启动图标，状态由窗口按钮表示
                            let list = c.listing();
                            let on = !list && it.wins.contains(&self.fg);
                            let q = R::new(x + 1.5, y + 3.0, p.w - 3.0, bh - 6.0);
                            if !list && it.wins.iter().any(|h| self.flash.contains(h)) { g.fill(q, 6.0, rgba(0xFF9F0A, 0.45)); } else if on { g.fill(q, 6.0, g.track()); }
                            let n = (bh - 16.0).clamp(16.0, if list { 22.0 } else { 30.0 });
                            let ir = R::new(x + (p.w - n) / 2.0, mid - n / 2.0 - if bh > 34.0 && !list { 1.0 } else { 0.0 }, n, n);
                            match self.icons.get(&it.icon_key(), if it.icon.is_empty() { &it.target } else { &it.icon }, it.wins.first().copied().unwrap_or(0), 64) {
                                Some(b) => g.image(&b, ir, 1.0),
                                None => g.fill(ir.inset(1.0), n * 0.22, g.track()),
                            }
                            if list { hits.push((R::new(x, 0.0, p.w, h), p.hit.clone())); x += p.w; continue; }
                            let state = it.wins.iter().filter_map(|h| tk.get(h)).find(|t| t.state != 0);
                            if let Some(t) = state { gauge(g, q, t); }
                            else if !it.wins.is_empty() { mark(g, &c, if c.dot_style == 0 { 2 } else { c.dot_style }, (x + p.w / 2.0, y + bh - 3.4), p.w - 14.0, on, false, true); }
                        }
                        D::Win(i, hw) => {
                            let it = &self.dock.items[*i];
                            let on = *hw == self.fg;
                            let q = R::new(x + 1.5, y + 3.0, p.w - 3.0, bh - 6.0);
                            g.fill(q, 6.0, if self.flash.contains(hw) { rgba(0xFF9F0A, 0.45) } else if on { g.track() } else { g.card() });
                            let n = (bh - 16.0).clamp(14.0, 20.0);
                            let wide = p.w > n + 40.0;
                            let ir = R::new(if wide { x + 9.0 } else { x + (p.w - n) / 2.0 }, mid - n / 2.0, n, n);
                            match self.icons.get(&it.icon_key(), if it.icon.is_empty() { &it.target } else { &it.icon }, *hw, 64) {
                                Some(b) => g.image(&b, ir, 1.0),
                                None => g.fill(ir.inset(1.0), n * 0.22, g.track()),
                            }
                            if wide { g.text(self.wins.iter().find(|w| w.hwnd == *hw).map(|w| w.title.as_str()).unwrap_or(&it.name), R::new(ir.x + n + 7.0, y, p.w - n - 25.0, bh), f - 0.5, false, Al::L, fg); }
                            if let Some(t) = tk.get(hw).filter(|t| t.state != 0) { gauge(g, q, t); }
                            else if on { mark(g, &c, if c.dot_style == 0 { 3 } else { c.dot_style }, (x + p.w / 2.0, y + bh - 3.4), p.w - 14.0, true, false, true); }
                        }
                        D::Text(s, bold, Al::C) => g.text(s, r, f - 1.0, *bold, Al::C, fg),
                        D::Text(s, bold, _) => g.text(s, R::new(x + 10.0, y, p.w - 19.0, bh), f, *bold, Al::L, fg),
                        D::Glyph(k) => g.glyph(*k, r, 10.0, fg),
                        D::Desks => for i in 0..st.desks.0.min(9) {
                            let on = i == st.desks.1;
                            g.circle(x + 11.5 + i as f32 * 11.0, mid, if on { 3.6 } else { 2.6 }, if on { fg } else { g.fg2() });
                        },
                        D::Tray(i) => {
                            let ic = &mut tray[*i];
                            let n = c.bar_icon + 1.0;
                            if let Some(Some(bm)) = b.tray.borrow().get(&ic.rev) { g.image(bm, R::new(x + (p.w - n) / 2.0, mid - n / 2.0, n, n), 1.0); }
                            let (l, t) = (self.screen.left, b.surf.y);
                            ic.rect = RECT { left: l + (x * s) as i32, top: t + (y * s) as i32, right: l + ((x + p.w) * s) as i32, bottom: t + (h * s) as i32 };
                        }
                        D::Bell(n) => {
                            match &pics[3] { Some(b) => g.image(b, R::new(x + (p.w - c.bar_icon) / 2.0, mid - c.bar_icon / 2.0, c.bar_icon, c.bar_icon), if c.dnd { 0.45 } else { 1.0 }), None => g.glyph(if c.dnd { 0xE7ED } else { 0xEA8F }, r, c.bar_icon, fg) }
                            if *n > 0 && !c.dnd { g.circle(x + p.w / 2.0 + c.bar_icon * 0.32, mid - c.bar_icon * 0.30, 3.2, rgba(0xFF3B30, 1.0)); }
                        }
                        D::Status => {
                            let mut k = x + 3.0;
                            if let Some((p, ac)) = st.battery.filter(|_| c.st_battery) {
                                if c.st_percent {
                                    let t = format!("{p}%");
                                    let w = g.width(&t, f - 1.0, false);
                                    g.text(&t, R::new(k + 4.0, y, w + 1.0, bh), f - 1.0, false, Al::L, fg);
                                    k += w + 6.0;
                                }
                                battery(g, k + 6.0, mid, p, ac);
                                k += 40.0;
                            }
                            for (on, gl) in [(c.st_net, wifi_glyph(st.net)), (c.st_volume, vol_glyph(st.vol)), (c.st_control, 0xE9E9)] {
                                if !on { continue; }
                                if let (0xE9E9, Some(b)) = (gl, &pics[2]) { g.image(b, R::new(k + 5.5, mid - c.bar_icon / 2.0, c.bar_icon, c.bar_icon), 1.0); } else { g.glyph(gl, R::new(k, y, c.bar_icon + 11.0, bh), c.bar_icon, fg); }
                                k += c.bar_icon + 11.0;
                            }
                        }
                    }
                    // 点击范围延伸到屏幕边缘
                    hits.push((R::new(x, 0.0, p.w, h), p.hit.clone()));
                    x += p.w;
                }
            }
        });
        g.ink.set(0);
        if !away {
            tray::set_rects(&tray);
            *tray::BAR.lock().unwrap() = Some((RECT { left: self.screen.left, top, right: self.screen.right, bottom: top + (h * s).round() as i32 }, if c.low() { 3 } else { 1 }));
        }
        self.bar.hits = hits;
        if !away && was != (self.bar.plate, self.bar.ink) && self.island.is_some() { self.island_draw(); }
        // 动画层跟着内容移动；出现或消失时才需要重新安排
        if !away && self.bar.eq != eq { self.bar.eq = eq; self.anim(); }
    }

    pub fn bar_hit(&self, x: i32, y: i32) -> Option<Hit> {
        let (x, y) = self.bar.surf.to_logical(x, y);
        self.bar.hits.iter().find(|h| h.0.has(x, y)).map(|h| h.1.clone())
    }

    /// 任务按钮对应的 Dock 条目
    pub fn bar_item(&self, h: &Hit) -> Option<usize> {
        match h { Hit::Task(k) => self.dock.items.iter().position(|i| i.key == *k), Hit::Win(w) => self.dock.items.iter().position(|i| i.wins.contains(w)), _ => None }
    }
    /// 条目在栏上的位置：鼠标正指着它的某个窗口按钮时用那个按钮
    pub fn task_rect(&self, i: usize) -> R {
        if let Some(h) = self.bar.hover.as_ref().filter(|h| self.bar_item(h) == Some(i)) { return self.bar.rect(h); }
        self.bar.rect(&Hit::Task(self.dock.items[i].key.clone()))
    }

    pub fn bar_down(&mut self, b: u8, x: i32, y: i32, dbl: bool) {
        let hit = self.bar_hit(x, y);
        if let Some(h @ (Hit::Task(_) | Hit::Win(_) | Hit::Tray(..))) = hit {
            self.bar.hold = Some(Hold { hit: h.clone(), b, x: self.bar.surf.to_logical(x, y).0, on: false });
            unsafe { SetCapture(self.bar.surf.hwnd); }
            if let Hit::Tray(hw, u) = h {
                self.close_pop();
                self.tray_send(hw, u, b, if dbl { tray::Phase::Dbl } else { tray::Phase::Down });
            }
            return;
        }
        self.bar_click(if dbl { 3 } else { b }, x, y);
    }
    pub fn bar_up(&mut self, b: u8, x: i32, y: i32) {
        let Some(d) = self.bar.hold.take() else { return };
        unsafe { let _ = ReleaseCapture(); }
        if d.on {
            if matches!(d.hit, Hit::Task(_)) { self.save_pins(); self.cfg.save(); self.sync_dock(); }
            return self.draw_bar();
        }
        // 移到别处再松开：取消
        if d.b != b || self.bar_hit(x, y).as_ref() != Some(&d.hit) { return; }
        if let Hit::Tray(hw, u) = d.hit { self.tray_send(hw, u, b, tray::Phase::Up); } else { self.bar_click(b, x, y); }
    }
    /// 按住任务按钮拖动：越过哪个就排到哪里。返回是否正在按住
    pub fn bar_drag(&mut self, x: i32, y: i32) -> bool {
        let lx = self.bar.surf.to_logical(x, y).0;
        let Some(d) = &mut self.bar.hold else { return false };
        if d.b != 0 || matches!(d.hit, Hit::Tray(..)) { return true; }
        if !d.on {
            if (lx - d.x).abs() <= 8.0 { return true; }
            d.on = true;
            self.bar.hover = self.bar.hold.as_ref().map(|d| d.hit.clone());
            self.untimer(crate::app::T_HOVER);
            self.close_pop();
        }
        let from = self.bar.hold.as_ref().map(|d| d.hit.clone());
        let to = self.bar.hits.iter().find(|h| lx >= h.0.x && lx < h.0.x + h.0.w).map(|h| h.1.clone());
        match (from, to) {
            (Some(a @ Hit::Task(_)), Some(b @ Hit::Task(_))) if a != b => if let (Some(i), Some(j)) = (self.bar_item(&a), self.bar_item(&b)) { self.shift_item(i, j); self.dock.dirty = true; self.draw_bar(); },
            (Some(Hit::Win(a)), Some(Hit::Win(b))) if a != b => {
                let at = |h| self.win_order.iter().position(|x| *x == h);
                if let (Some(i), Some(j)) = (at(a), at(b)) { let h = self.win_order.remove(i); self.win_order.insert(j, h); self.draw_bars(); }
            }
            _ => {}
        }
        true
    }

    /// btn：0 左 1 右 2 中 3 双击
    pub fn bar_click(&mut self, btn: u8, x: i32, y: i32) {
        let Some(h) = self.bar_hit(x, y) else {
            self.close_pop();
            if btn == 3 {
                match self.cfg.bar_dbl {
                    1 => { let f = self.front(); if f != 0 { tasks::zoom(f); } }
                    2 => { let w = (self.screen.right - self.screen.left) as f32 / self.scale; self.open(Kind::Apps, At::Mid(w / 2.0)); }
                    3 => tasks::keys(&[VK_LWIN, VK_D]),
                    _ => {}
                }
                return;
            }
            // 空白处右键：总菜单
            if btn == 1 { let p = self.bar.surf.to_logical(x, y).0; let m = self.dock_self_menu(); self.open(Kind::Menu(m), At::Below(p)); }
            return;
        };
        let r = self.bar.rect(&h);
        if let Hit::Task(_) | Hit::Win(_) = &h {
            let Some(i) = self.bar_item(&h) else { return };
            self.untimer(crate::app::T_HOVER);
            if let (Hit::Win(w), 0 | 3) = (&h, btn) {
                let w = *w;
                self.close_pop();
                if w == self.fg && !unsafe { IsIconic(tasks::hw(w)) }.as_bool() { if self.cfg.click_min { self.win_min(w); } } else { self.win_show(w); }
                return;
            }
            if let (Hit::Win(w), 2, 1) = (&h, btn, self.cfg.middle) { return self.win_close(*w); }
            return match btn { 1 => { let m = self.dock_menu(i); self.open(Kind::Menu(m), At::Mid(r.x + r.w / 2.0)) } 2 => self.dock_middle(i), _ => self.dock_click(i) };
        }
        if btn == 1 && h == Hit::Start { let m = self.system_menu(); return self.toggle(Kind::Menu(m), At::Below(r.x)); }
        if btn == 1 && h == Hit::Clock { return self.open_notes(); }
        if btn == 1 && h == Hit::Control {
            let f = |t: &str, k: &'static str, on: bool| mi(t, Act::Toggle(k)).check(on);
            let c = &self.cfg;
            let m = vec![f("显示电池", "st_battery", c.st_battery), f("显示电量百分比", "st_percent", c.st_percent), f("显示网络", "st_net", c.st_net), f("显示音量", "st_volume", c.st_volume), mi("控制中心显示什么…", Act::Goto(6)), mi("DeskGlaze 设置…", Act::Settings)];
            return self.toggle(Kind::Menu(m), At::Below(r.x));
        }
        match h {
            Hit::Start => { let at = self.start_at(); self.toggle(Kind::Apps, at) }
            Hit::Logo => self.toggle(Kind::Menu(self.system_menu()), At::Below(r.x)),
            Hit::User => self.toggle(Kind::Menu(self.user_menu()), At::Below(r.x)),
            Hit::App => self.toggle(Kind::Menu(self.app_menu()), At::Below(r.x)),
            Hit::Edit => self.toggle(Kind::Menu(edit_menu()), At::Below(r.x)),
            Hit::Window => self.toggle(Kind::Menu(self.window_menu()), At::Below(r.x)),
            Hit::Native(i) => { let m = self.native_popup(i); self.toggle(Kind::Menu(m), At::Below(r.x)) }
            Hit::More => self.toggle(Kind::Tray, At::BelowRight(r.x + r.w + 60.0)),
            Hit::Ime => { self.close_pop(); tasks::keys(&[VK_LWIN, VK_SPACE]); }
            Hit::Desk => { self.close_pop(); tasks::keys(&[VK_LWIN, VK_TAB]); }
            Hit::Control => self.open_control(At::BelowRight(r.x + r.w)),
            Hit::Clock => self.toggle(Kind::Clock, At::BelowRight(r.x + r.w)),
            Hit::Bell => self.open_notes(),
            Hit::Tray(..) | Hit::Gap | Hit::Task(_) | Hit::Win(_) => {}
        }
    }

    /// 从开始按钮打开应用面板的位置：按钮靠左时贴着它，否则在屏幕中间
    pub fn start_at(&self) -> At {
        let w = (self.screen.right - self.screen.left) as f32 / self.scale;
        let r = self.bar.rect(&Hit::Start);
        if r.x < w * 0.22 { At::Below(r.x.max(8.0)) } else { At::Mid(w / 2.0) }
    }

    /// 从托盘面板里点：鼠标已经松开，按下和松开一起补上
    pub fn tray_click(&mut self, hw: isize, uid: u32, btn: u8) {
        self.tray_send(hw, uid, btn, tray::Phase::Down);
        self.tray_send(hw, uid, btn, tray::Phase::Up);
    }
    /// 鼠标在顶栏上移动或离开（None）：把悬停转告托盘应用
    pub fn tray_hover(&mut self, h: Option<&Hit>) {
        let now = match h { Some(Hit::Tray(a, b)) => Some((*a, *b)), _ => None };
        let was = std::mem::replace(&mut self.bar.on_tray, now);
        if now.is_none() && was.is_none() { return; }
        if now != was {
            self.untimer(crate::app::T_TIP);
            if let Some(k) = was { self.tray_tell(k, tray::Hover::Leave); }
            if now.is_some() { self.timer(crate::app::T_TIP, 400); }
        }
        if let Some(k) = now { self.tray_tell(k, tray::Hover::Move); }
    }
    pub fn tray_tell(&self, k: (isize, u32), what: tray::Hover) {
        let i = tray::ICONS.lock().unwrap().iter().find(|i| (i.hwnd, i.uid) == k).cloned();
        let mut p = POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        if let Some(i) = i { tray::hover(&i, what, p.x, p.y); }
    }
    fn tray_send(&mut self, hw: isize, uid: u32, btn: u8, ph: tray::Phase) {
        if btn == 1 { self.tray_at = Some(std::time::Instant::now()); crate::fx::hush(); }
        let i = tray::ICONS.lock().unwrap().iter().find(|i| i.hwnd == hw && i.uid == uid).cloned();
        let mut p = POINT::default();
        unsafe { let _ = GetCursorPos(&mut p); }
        if let Some(i) = i { tray::click(&i, btn, ph, p.x, p.y); }
    }
}

/// explorer 自己的音量 / 网络图标由控制中心代替
/// 用 rev 判断有没有图：快照会省去已缓存图标的像素，px 为空不代表没有图
impl crate::config::Config {
    /// (直接显示的, 收进「更多」的)，都是 tray 里的下标
    pub fn tray_split(&self, tray: &[tray::Icon]) -> (Vec<usize>, Vec<usize>) {
        let vis: Vec<usize> = (0..tray.len()).filter(|&i| shown(&tray[i])).collect();
        // 单独指定过这个图标的照办，否则按整个程序的
        let set = |k: String| self.trays.iter().find(|t| t.0 == k).map(|t| t.1);
        let want: Vec<_> = vis.iter().map(|&i| set(tray[i].own()).or_else(|| set(tray[i].key()))).collect();
        let (a, b) = tray::split(&want, &vis.iter().map(|&i| tray[i].promoted).collect::<Vec<_>>(), self.tray_max as usize);
        (a.into_iter().map(|k| vis[k]).collect(), b.into_iter().map(|k| vis[k]).collect())
    }
    /// 改这个图标时记在哪个键下：程序有几个图标、或者单独指定过它，就只改它；否则记程序名
    pub fn tray_key(&self, i: &tray::Icon, all: &[tray::Icon]) -> String {
        let own = i.own();
        if tray::twin(i, all) || self.trays.iter().any(|t| t.0 == own) { own } else { i.key() }
    }
}
pub fn shown(i: &tray::Icon) -> bool { !i.hidden && i.rev != 0 &&!i.exe.to_lowercase().ends_with("\\explorer.exe") }

/// 任务按钮底部的进度条
fn gauge(g: &Gfx, q: R, t: &tray::Task) {
    let k = if t.state == 1 { 1.0 } else { (t.progress as f32 / 65534.0).clamp(0.04, 1.0) };
    let b = R::new(q.x + 5.0, q.y + q.h - 2.0, q.w - 10.0, 2.6);
    g.fill(b, 1.3, g.track());
    g.fill(R { w: b.w * k, ..b }, 1.3, match t.state { 4 => rgba(0xFF453A, 1.0), 8 => rgba(0xFFD60A, 1.0), _ => rgba(0x32D74B, 1.0) });
}
/// 运行指示。style：1 圆点 2 短线 3 长条 4 方块 5 无；wide 是长条的长度，side 为真时竖着画
pub fn mark(g: &Gfx, o: &crate::config::Opts, style: u8, (x, y): (f32, f32), wide: f32, on: bool, side: bool, bar: bool) {
    let c = match (on, o.dot_accent || (bar && o.dot_style == 0)) { (true, true) => g.accent, (true, false) => g.fg(), _ => g.fg2() };
    let (w, h) = match style {
        1 => { let k = if on { 2.2 } else { 1.9 }; return g.circle(x, y, k, c); }
        2 => (if on { 15.0 } else { 6.0 }, 2.6),
        3 => (if on { wide } else { wide * 0.55 }, 2.6),
        4 => (if on { 5.0 } else { 4.0 }, if on { 5.0 } else { 4.0 }),
        _ => return,
    };
    let (w, h) = if side { (h, w) } else { (w, h) };
    g.fill(R::new(x - w / 2.0, y - h / 2.0, w, h), if style == 4 { 1.0 } else { 1.3 }, c);
}

/// 自绘标志：四格圆角方块
pub fn logo(g: &Gfx, kind: u8, cx: f32, cy: f32, c: C, k: f32) {
    match kind {
        1 => { g.stroke(R::new(cx - 6.0 * k, cy - 6.0 * k, 12.0 * k, 12.0 * k), 6.0 * k, c, 2.2 * k); return g.circle(cx, cy, 2.2 * k, c); }
        2 => { for i in 0..3 { g.fill(R::new(cx - 7.0 * k, cy + (i as f32 * 4.8 - 5.6) * k, 14.0 * k, 1.8 * k), 0.9 * k, c); } return; }
        3 => return g.glyph(0xE735, R::new(cx - 10.0 * k, cy - 10.0 * k, 20.0 * k, 20.0 * k), 15.0 * k, c),
        4 => { for i in 0..9 { g.circle(cx + ((i % 3) as f32 - 1.0) * 5.4 * k, cy + ((i / 3) as f32 - 1.0) * 5.4 * k, 1.7 * k, c); } return; }
        5 => { g.stroke(R::new(cx - 6.6 * k, cy - 6.6 * k, 13.2 * k, 13.2 * k), 6.6 * k, c, 1.7 * k); return; }
        _ => {}
    }
    for (i, j) in [(-1.0, -1.0), (0.0, -1.0), (-1.0, 0.0), (0.0, 0.0)] {
        g.fill(R::new(cx + (i * 7.0 + 0.4) * k, cy + (j * 7.0 + 0.4) * k, 6.0 * k, 6.0 * k), 1.8 * k, c);
    }
}

pub fn battery(g: &Gfx, x: f32, cy: f32, p: u8, ac: bool) {
    let r = R::new(x, cy - 6.0, 24.0, 12.0);
    g.stroke(r, 3.5, g.fg2(), 1.0);
    g.fill(R::new(x + 25.2, cy - 2.0, 1.8, 4.0), 0.9, g.fg2());
    let c = if ac { rgba(0x30D158, 1.0) } else if p <= 20 { rgba(0xFF453A, 1.0) } else { g.fg() };
    g.fill(R::new(x + 2.0, cy - 4.0, 20.0 * p as f32 / 100.0, 8.0), 2.0, c);
    if ac { g.glyph(0xE945, r, 9.0, g.fg()); }
}

#[cfg(test)]
mod tests {
    use super::arrange;
    #[test]
    fn zones() {
        // 正常：左贴左、中居中、右贴右
        let p = arrange([&[50.0, 50.0], &[100.0], &[30.0, 70.0]], 0.0, 1000.0);
        assert_eq!(p, [(0.0, 0, 2), (450.0, 0, 1), (900.0, 0, 2)]);
        // 左侧太长：截断，不与中间重叠
        assert_eq!(arrange([&[200.0; 9], &[100.0], &[]], 0.0, 1000.0)[0].2, 2);
        // 右侧太长：舍弃最左边的块
        assert_eq!(arrange([&[], &[], &[400.0, 400.0, 300.0]], 0.0, 1000.0)[2], (300.0, 1, 3));
    }
    #[test]
    fn menu_text() {
        assert_eq!(super::clean("文件(&F)"), "文件");
        assert_eq!(super::clean("&Open...\tCtrl+O"), "Open...");
        assert_eq!(super::clean("A && B"), "A & B");
    }
}
