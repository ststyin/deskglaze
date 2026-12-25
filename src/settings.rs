//! 设置窗口：左侧分类、右侧分组卡片，每一行对应配置里的一个键，改完立即生效。
//! 与弹出面板不同，它是一个普通窗口：可拖动、最小化、拉高，点别处不会消失。
use crate::app::*;
use crate::config::*;
use crate::gfx::*;
use crate::popup::*;
use crate::*;
use windows::Win32::UI::Input::Ime::ImmAssociateContextEx;

/// 边栏与内容区的宽度
const SIDE: f32 = 176.0;
const W: f32 = 520.0;
/// 内容区左边缘
const CX: f32 = M + SIDE;
/// 标题行高度
const TOP: f32 = 52.0;
const TABS: [(&str, u32, u32); 9] = [("风格", 0xE790, 0xBF5AF2), ("Dock", 0xE90E, 0x0A84FF), ("顶栏", 0xE7F4, 0x5E5CE6), ("灵动岛", 0xE81E, 0x30B94D), ("面板", 0xE71D, 0xFF9F0A), ("图标", 0xEB9F, 0xFF375F), ("控制中心", 0xE9E9, 0x64748B), ("通知", 0xEA8F, 0xFF453A), ("系统", 0xE713, 0x8E8E93)];
pub const ISLAND: usize = 3;
pub const SYS: usize = 8;
const ACCENTS: [u32; 8] = [0x0A84FF, 0x5E5CE6, 0xBF5AF2, 0xFF375F, 0xFF453A, 0xFF9F0A, 0x30D158, 0x8E8E93];
const CLOCKS: [&str; 6] = ["M月d日 ddd  HH:mm", "ddd HH:mm", "HH:mm", "tth:mm", "yyyy-MM-dd HH:mm", "M/d ddd tth:mm"];
const APP_KEYS: [(&str, &str); 4] = [("关闭", ""), ("Alt+空格", "alt+space"), ("Ctrl+`", "ctrl+`"), ("Ctrl+Alt+空格", "ctrl+alt+space")];

/// 设置里的卡片、按钮：比面板的更实，加一圈细边，分组才看得清
fn plate(g: &Gfx, r: R, rad: f32) {
    g.fill(r, rad, if g.dark { rgba(0xFFFFFF, 0.075) } else { rgba(0xFFFFFF, 0.78) });
    g.stroke(r.inset(0.4), rad - 0.4, if g.dark { rgba(0xFFFFFF, 0.07) } else { rgba(0, 0.06) }, 0.8);
}
fn mix(a: C, b: C, k: f32) -> C { let f = |a: f32, b: f32| a + (b - a) * k; C { r: f(a.r, b.r), g: f(a.g, b.g), b: f(a.b, b.b), a: f(a.a, b.a) } }

/// 逐行排版；滚出可视区的部分不接收点击。
/// 卡片要先知道高度才能画底色：测量那一遍记下各组高度，正式绘制时取用
struct Rows<'a> { g: &'a Gfx, hits: &'a mut Vec<(R, Act)>, m: (f32, f32), y: f32, top: f32, bot: f32, o: Opts, tall: &'a std::cell::RefCell<Vec<f32>>, gi: usize, from: Option<f32>, last: f32, glide: &'a crate::glide::Glide }
impl Rows<'_> {
    const X: f32 = CX + 30.0;
    /// 控件的左、右边缘
    const L: f32 = CX + 172.0;
    const R: f32 = CX + W - 30.0;
    fn over(&self, r: R) -> bool { r.has(self.m.0, self.m.1) && self.m.1 >= self.top && self.m.1 < self.bot }
    fn hit(&mut self, r: R, a: Act) {
        let (t, b) = (r.y.max(self.top), (r.y + r.h).min(self.bot));
        if b > t { self.hits.push((R::new(r.x, t, r.w, b - t), a)); }
    }
    /// 这一组里叫 t 的东西滑到 to；测量时直接就位
    fn go(&self, t: &str, part: &str, to: f32) -> f32 {
        if self.g.dry.get() { return to; }
        self.glide.at_in(&format!("{}{part}{t}", self.gi), to, R::new(CX, self.y - 1.0, W, 52.0))
    }
    /// 开始一行：需要时开新卡片，行间画细线
    fn row(&mut self) {
        if self.last == self.y { return; }
        self.last = self.y;
        if self.from.is_some() { self.g.fill(R::new(Self::X, self.y - 0.5, Self::R - Self::X, 0.7), 0.0, self.g.line()); return; }
        self.from = Some(self.y);
        if !self.g.dry.get() { if let Some(h) = self.tall.borrow().get(self.gi) { plate(self.g, R::new(CX + 18.0, self.y, W - 36.0, *h), 12.0); } }
        self.gi += 1;
    }
    /// 结束当前卡片
    fn end(&mut self) {
        let Some(f) = self.from.take() else { return };
        if self.g.dry.get() { self.tall.borrow_mut().push(self.y - f); }
        self.y += 8.0;
    }
    fn head(&mut self, t: &str) {
        self.end();
        self.y += 6.0;
        self.g.text(t, R::new(CX + 26.0, self.y, 400.0, 20.0), 13.0, true, Al::L, self.g.fg());
        self.y += 26.0;
    }
    fn note(&mut self, t: &str) {
        self.end();
        self.g.text(t, R::new(CX + 26.0, self.y - 3.0, W - 52.0, 18.0), 11.0, false, Al::L, self.g.fg2());
        self.y += 20.0;
    }
    fn label(&self, t: &str) { self.g.text(t, R::new(Self::X, self.y, Self::L - Self::X, 38.0), 13.0, false, Al::L, self.g.fg()); }
    fn switch(&mut self, t: &str, sub: &str, v: bool, a: Act) {
        self.row();
        let g = self.g;
        let h = if sub.is_empty() { 38.0 } else { 50.0 };
        g.text(t, R::new(Self::X, self.y + if sub.is_empty() { 0.0 } else { 7.0 }, W - 160.0, if sub.is_empty() { h } else { 20.0 }), 13.0, false, Al::L, g.fg());
        if !sub.is_empty() { g.text(sub, R::new(Self::X, self.y + 26.0, W - 150.0, 16.0), 11.0, false, Al::L, g.fg2()); }
        let b = R::new(Self::R - 40.0, self.y + h / 2.0 - 10.5, 40.0, 21.0);
        let k = self.go(t, "开关", v as u8 as f32);
        g.fill(b, 10.5, mix(g.track(), g.accent, k));
        g.knob(R::new(b.x + 2.0 + 13.0 * k, b.y + 2.0, 23.0, 17.0));
        self.hit(R::new(CX + 18.0, self.y, W - 36.0, h), a);
        self.y += h;
    }
    fn flip(&mut self, t: &str, k: &'static str) { let v = self.o.flag(k).is_some_and(|b| *b); self.switch(t, "", v, Act::Toggle(k)); }
    fn slide_at(&mut self, t: &str, v: f32, show: &str, a: Act) {
        self.row();
        let g = self.g;
        self.label(t);
        g.text(show, R::new(Self::R - 64.0, self.y, 64.0, 38.0), 12.0, false, Al::R, g.fg2());
        let mut h = vec![];
        slider(g, &mut h, Self::L, self.y + 6.0, Self::R - Self::L - 74.0, v, 0, a);
        for (r, a) in h { self.hit(r, a); }
        self.y += 38.0;
    }
    fn slide(&mut self, t: &str, k: &'static str, show: impl Fn(f32) -> String) {
        let Some((v, lo, hi)) = self.o.num(k) else { return };
        let v = *v;
        self.slide_at(t, (v - lo) / (hi - lo), &show(v), Act::Slide(k));
    }
    /// 右侧分段选择
    fn seg(&mut self, t: &str, x: f32, opts: &[&str], cur: Option<usize>, a: impl Fn(usize) -> Act) {
        self.row();
        let g = self.g;
        self.label(t);
        let bg = R::new(x, self.y + 6.0, Self::R - x, 26.0);
        g.fill(bg, 13.0, g.track());
        // 按文字长短分配宽度，长选项不会被截断
        let tw: Vec<f32> = opts.iter().map(|s| g.width(s, 12.0, false) + 12.0).collect();
        let extra = (bg.w - tw.iter().sum::<f32>()) / opts.len() as f32;
        let mut x = bg.x;
        if let Some(c) = cur.filter(|c| *c < opts.len()) {
            let (px, pw) = (tw[..c].iter().sum::<f32>() + extra * c as f32, tw[c] + extra);
            g.knob(R::new(bg.x + self.go(t, "左", px), bg.y, self.go(t, "宽", pw), 26.0).inset(2.0));
        }
        for (i, s) in opts.iter().enumerate() {
            let r = R::new(x, bg.y, tw[i] + extra, 26.0);
            x += r.w;
            let on = cur == Some(i);
            if !on && self.over(r) { g.fill(r.inset(2.0), 11.0, g.hover()); }
            g.text(s, r, 12.0, on, Al::C, if on { g.on_knob() } else { g.fg() });
            self.hit(r, a(i));
        }
        self.y += 38.0;
    }
    fn pick(&mut self, t: &str, k: &'static str, opts: &[&str]) {
        let c = self.o.pick(k).map(|p| *p.0 as usize);
        self.seg(t, Self::L, opts, c, |i| Act::Pick(k, i as u8));
    }
    /// 选项很多时用左右箭头切换
    fn cycle(&mut self, t: &str, k: &'static str, opts: &[&str]) {
        let Some(v) = self.o.pick(k).map(|p| *p.0 as usize) else { return };
        self.row();
        let (g, n) = (self.g, opts.len());
        self.label(t);
        let b = R::new(Self::R - 170.0, self.y + 6.0, 170.0, 26.0);
        g.fill(b, 13.0, g.track());
        g.text(opts[v.min(n - 1)], R::new(b.x + 28.0, b.y, b.w - 56.0, b.h), 12.0, v != 0, Al::C, g.fg());
        self.hit(b, Act::Pick(k, ((v + 1) % n) as u8));
        for (x, c, to) in [(b.x + 2.0, 0xE76B, (v + n - 1) % n), (b.x + b.w - 28.0, 0xE76C, (v + 1) % n)] {
            let q = R::new(x, b.y, 26.0, 26.0);
            if self.over(q) { g.fill(q.inset(2.0), 11.0, g.hover()); }
            g.glyph(c, q, 9.0, g.fg2());
            self.hit(q, Act::Pick(k, to as u8));
        }
        self.y += 38.0;
    }
    /// 颜色圆点；None 是「自动」
    fn dots(&mut self, t: &str, cs: &[Option<u32>], cur: Option<u32>, a: impl Fn(Option<u32>) -> Act) {
        self.row();
        let g = self.g;
        self.label(t);
        let mut x = Self::R - cs.len() as f32 * 30.0;
        for c in cs {
            let q = R::new(x + 4.0, self.y + 6.0, 26.0, 26.0);
            g.circle(q.x + 13.0, q.y + 13.0, 9.0, c.map(|c| rgba(c, 1.0)).unwrap_or(g.track()));
            if c.is_none() { g.text("A", q, 11.0, true, Al::C, g.fg()); }
            if *c == cur { g.stroke(q.inset(1.0), 12.0, if let Some(c) = c { rgba(*c, 1.0) } else { g.fg2() }, 1.8); }
            self.hit(q, a(*c));
            x += 30.0;
        }
        self.y += 38.0;
    }
    /// 图标预览 + 更换 / 恢复
    fn icon(&mut self, name: &str, key: &str, set: bool, draw: impl Fn(&Gfx, R)) {
        self.row();
        let g = self.g;
        if self.y < self.bot && self.y + 44.0 > self.top && !g.dry.get() { draw(g, R::new(Self::X, self.y + 6.0, 32.0, 32.0)); }
        g.text(name, R::new(Self::X + 44.0, self.y, 230.0, 44.0), 13.0, false, Al::L, g.fg());
        let fg = g.fg();
        self.btn(R::new(Self::R - 58.0, self.y + 9.0, 58.0, 26.0), "更换", fg, Act::PickIcon(key.into()));
        if set { self.btn(R::new(Self::R - 122.0, self.y + 9.0, 58.0, 26.0), "恢复", fg, Act::ClearIcon(key.into())); }
        self.y += 44.0;
    }
    fn btn(&mut self, r: R, t: &str, c: C, a: Act) {
        let g = self.g;
        let rad = (r.h * 0.3).min(9.0);
        plate(g, r, rad);
        if self.over(r) { g.fill(r, rad, g.hover()); }
        g.text(t, r, 12.5, false, Al::C, c);
        self.hit(r, a);
    }
    /// 一行等宽按钮
    fn btns(&mut self, v: Vec<(&str, C, Act)>) {
        self.end();
        let n = v.len() as f32;
        let w = (W - 36.0 - (n - 1.0) * 8.0) / n;
        for (i, (t, c, a)) in v.into_iter().enumerate() { self.btn(R::new(CX + 18.0 + i as f32 * (w + 8.0), self.y, w, 30.0), t, c, a); }
        self.y += 40.0;
    }
    fn field(&mut self, t: &str, v: &str, on: bool, a: Act) {
        self.row();
        let g = self.g;
        self.label(t);
        let r = R::new(Self::L, self.y + 6.0, Self::R - Self::L, 26.0);
        g.fill(r, 7.0, g.track());
        if on { g.stroke(r.inset(0.5), 6.5, g.accent, 1.6); }
        // 太长时显示末尾，光标始终可见
        let mut s = v;
        while g.width(s, 12.5, false) > r.w - 20.0 { let mut c = s.chars(); c.next(); s = c.as_str(); }
        g.text(s, R::new(r.x + 9.0, r.y, r.w - 12.0, r.h), 12.5, false, Al::L, g.fg());
        if on { g.fill(R::new(r.x + 10.0 + g.width(s, 12.5, false), r.y + 5.0, 1.5, 16.0), 0.0, g.accent); }
        self.hit(r, a);
        self.y += 38.0;
    }
}

/// 方案文件，就是一份完整的配置
fn slot(i: u8) -> std::path::PathBuf { dir().join(format!("slot{i}.ini")) }
fn px(v: f32) -> String { format!("{v:.0}") }
fn pc(v: f32) -> String { format!("{:.0}%", v * 100.0) }

impl App {
    pub fn settings(&self, g: &Gfx, p: &Popup, hits: &mut Vec<(R, Act)>) -> (f32, f32, f32) {
        let s = self.scale;
        let sh = (self.screen.bottom - self.screen.top) as f32 / s;
        // 绿色按钮只拉高，与 macOS 的系统设置一致
        let full = sh - self.cfg.bar_top() - self.floor(true) - 12.0;
        let h = if p.zoom { full } else { full.clamp(320.0, 620.0) };
        let rad = self.pop_rad(&p.kind);
        // 内容区近乎不透明，边栏透出玻璃
        g.clip(Some(R::new(CX, M, W, h)));
        let ground = if g.pal > 0 { g.base(0.90) } else if g.dark { rgba(0x1E1E20, 0.88) } else { rgba(0xF1F1F4, 0.90) };
        g.fill(R::new(CX - 40.0, M, W + 40.0, h), rad, ground);
        g.clip(None);
        g.fill(R::new(CX - 0.7, M + 1.0, 0.7, h - 2.0), 0.0, g.line());
        hits.push((R::new(M, M, SIDE + W, TOP), Act::WinMove));

        // 红黄绿按钮，鼠标靠近时显示符号
        let near = R::new(M + 10.0, M + 10.0, 70.0, 28.0).has(p.mouse.0, p.mouse.1);
        for (i, (c, k)) in [(0xFF5F57, 0xE711), (0xFEBC2E, 0xE738), (0x28C840, 0xE740)].into_iter().enumerate() {
            let (x, y) = (M + 25.0 + i as f32 * 20.0, M + 24.0);
            g.circle(x, y, 6.3, rgba(c, 1.0));
            g.stroke(R::new(x - 6.0, y - 6.0, 12.0, 12.0), 6.0, rgba(0, 0.14), 0.6);
            if near { g.glyph(k, R::new(x - 6.0, y - 6.0, 12.0, 12.0), 7.0, rgba(0, 0.62)); }
            hits.push((R::new(x - 10.0, y - 11.0, 20.0, 22.0), Act::Win(i as u8)));
        }
        // 选中的底色滑到新的一项，文字颜色跟着它变
        let at = if g.dry.get() { p.tab as f32 } else { self.glide.at_in("#tab", p.tab as f32, R::new(M, M + TOP - 2.0, SIDE, TABS.len() as f32 * 34.0 + 4.0)) };
        g.fill(R::new(M + 10.0, M + TOP + at * 34.0, SIDE - 20.0, 32.0), 9.0, g.accent);
        for (i, (t, ic, c)) in TABS.into_iter().enumerate() {
            let r = R::new(M + 10.0, M + TOP + i as f32 * 34.0, SIDE - 20.0, 32.0);
            let on = (1.0 - (at - i as f32).abs()).max(0.0);
            if p.tab != i && r.has(p.mouse.0, p.mouse.1) { g.fill(r, 9.0, g.hover()); }
            let q = R::new(r.x + 8.0, r.y + 5.5, 21.0, 21.0);
            g.fill(q, 5.5, rgba(c, 1.0));
            g.fill(R::new(q.x, q.y, 21.0, 10.0), 5.5, rgba(0xFFFFFF, 0.12));
            // 图标与强调色相近时也分得开
            if on > 0.0 { g.stroke(q.inset(-0.5), 6.0, rgba(0xFFFFFF, 0.55 * on), 1.0); }
            g.glyph(ic, q, 12.0, rgba(0xFFFFFF, 1.0));
            g.text(t, R::new(r.x + 38.0, r.y, r.w - 40.0, 32.0), 13.0, false, Al::L, mix(g.fg(), rgba(0xFFFFFF, 1.0), on));
            hits.push((r, Act::Tab(i)));
        }

        g.text(TABS[p.tab].0, R::new(CX + 24.0, M + 11.0, 380.0, 30.0), 17.0, true, Al::L, g.fg());

        let (top, bot) = (M + TOP, M + h - 1.0);
        if g.dry.get() { self.tall.borrow_mut().clear(); }
        // 换页时新内容淡入，同时往上靠一点
        let k = if g.dry.get() { 1.0 } else { self.glide.page(&format!("{}", p.tab)) };
        let drop = (1.0 - k) * 10.0;
        let view = R::new(CX, top, W, bot - top);
        if !g.dry.get() && (k < 1.0 || self.glide.wheel.get().is_some()) { self.glide.mark(R::new(CX, top - 2.0, W, bot - top + 3.0)); }
        if k < 1.0 { g.sheer(view, k); }
        g.clip(Some(view));
        let mut r = Rows { g, hits, m: p.mouse, y: top - p.scroll + drop, top, bot, o: self.cfg.o, tall: &self.tall, gi: 0, from: None, last: f32::MIN, glide: &self.glide };
        match p.tab {
            0 => self.tab_style(&mut r),
            1 => self.tab_dock(&mut r),
            2 => self.tab_bar(&mut r),
            3 => self.tab_island(&mut r, p),
            4 => self.tab_panel(&mut r),
            5 => self.tab_icons(&mut r),
            6 => self.tab_control(&mut r),
            7 => self.tab_note(&mut r),
            _ => self.tab_sys(&mut r),
        }
        r.end();
        let max = (r.y - drop + p.scroll - bot + 14.0).max(0.0);
        g.clip(None);
        if k < 1.0 { g.unlayer(); }
        // 还有内容时在边缘淡出，不生硬地切断
        let solid = C { a: 1.0, ..ground };
        let more = ((max - p.scroll) / 24.0).clamp(0.0, 1.0);
        if more > 0.0 {
            // 与窗口同样的圆角，不从角上溢出去
            g.clip(Some(R::new(CX, bot - 26.0, W, 27.0)));
            g.wash(R::new(CX - 40.0, bot - 52.0, W + 39.0, 52.0), rad - 1.0, &[C { a: 0.0, ..solid }, C { a: 0.0, ..solid }, C { a: 0.85 * more, ..solid }]);
            g.clip(None);
        }
        let under = (p.scroll / 16.0).clamp(0.0, 1.0);
        if under > 0.0 { let l = g.line(); g.fill(R::new(CX, top - 0.7, W, 0.7), 0.0, C { a: l.a * under, ..l }); }
        if max > 0.0 {
            let vh = bot - top;
            let k = vh / (vh + max);
            g.fill(R::new(CX + W - 9.0, top + 2.0 + (vh * (1.0 - k) - 14.0).max(0.0) * p.scroll / max, 4.0, vh * k - 4.0), 2.0, g.track());
        }
        (SIDE + W, h, max)
    }

    fn tab_style(&self, r: &mut Rows) {
        let g = r.g;
        r.head("配色");
        let sw = (W - 36.0 - 10.0) / 2.0;
        for (i, p) in crate::config::PALS.iter().enumerate() {
            let q = R::new(CX + 18.0 + i as f32 * (sw + 10.0), r.y, sw, 36.0);
            let (bg, fg) = if g.dark { p.dark } else { p.light };
            g.fill(q, 10.0, rgba(bg, 1.0));
            g.stroke(q.inset(0.5), 9.5, g.line(), 1.0);
            g.circle(q.x + 16.0, q.y + 18.0, 5.5, rgba(p.accent, 1.0));
            g.text(p.name, R::new(q.x + 28.0, q.y, sw - 32.0, 36.0), 12.0, true, Al::L, rgba(fg, 1.0));
            let on = self.cfg.palette as usize == i;
            if on || r.over(q) { g.stroke(q.inset(-2.0), 12.0, if on { g.accent } else { g.track() }, 2.0); }
            r.hit(q, Act::Pick("palette", i as u8));
        }
        r.y += 44.0;
        r.head("外观");
        r.pick("模式", "theme", &["跟随系统", "浅色", "深色", "夜间自动"]);
        let cs: Vec<_> = std::iter::once(None).chain(ACCENTS.map(Some)).collect();
        r.dots("强调色", &cs, (!self.cfg.accent_auto).then_some(self.cfg.accent), |c| Act::Accent(c.unwrap_or(u32::MAX)));
        r.note("第一个「A」是自动：从桌面壁纸里取色，换壁纸时跟着变");
        r.pick("界面字体", "font", &["系统", "雅黑", "等线", "宋体", "楷体"]);
        r.head("图标");
        r.flip("统一图标形状（圆角方块）", "tile");
        r.pick("图标配色", "icon_look", &["原色", "黑白", "染成强调色", "淡雅"]);
        r.pick("运行指示", "dot_style", &["默认", "圆点", "短线", "长条", "方块", "无"]);
        r.flip("运行指示使用强调色", "dot_accent");
        r.head("边缘");
        r.slide("边框明显程度", "edge", pc);
        r.slide("阴影深浅", "shadow", pc);
        r.pick("顶栏分组胶囊", "bar_pill", &["不用", "每个区域一块", "每个模块一块"]);
        r.head("Dock 材质");
        r.pick("材质", "style", &["毛玻璃", "液态玻璃", "透明", "纯色"]);
        r.slide("底色浓度", "alpha", pc);
        r.switch("真正的液态玻璃", "显卡实时折射窗口后面的画面，更费电", self.cfg.lens, Act::Toggle("lens"));
        if self.cfg.lens && !crate::lens::on() { r.note("当前没有生效：显卡不支持，或系统关闭了「透明效果」"); }
        if self.cfg.needs_glass() { r.slide("模糊强度", "blur", pc); }
        if !sys::transparency() { r.note("系统已关闭「透明效果」，毛玻璃与液态玻璃会显示为接近不透明"); }
        r.head("我的方案");
        for i in 1..=3u8 {
            let have = slot(i).metadata().and_then(|m| m.modified()).ok().map(|t| t.elapsed().map(|d| d.as_secs()).unwrap_or(0));
            r.row();
            g.text(&format!("方案 {i}"), R::new(Rows::X, r.y, 70.0, 38.0), 13.0, false, Al::L, g.fg());
            g.text(&match have { None => "还没有保存".into(), Some(s) if s < 60 => "刚刚保存".into(), Some(s) => format!("{}前保存", crate::monitor::span(s)) }, R::new(Rows::X + 74.0, r.y, 200.0, 38.0), 11.5, false, Al::L, g.fg2());
            let fg = g.fg();
            r.btn(R::new(Rows::R - 64.0, r.y + 6.0, 64.0, 26.0), if have.is_some() { "覆盖" } else { "保存" }, fg, Act::Slot(i, true));
            if have.is_some() { let c = g.accent; r.btn(R::new(Rows::R - 134.0, r.y + 6.0, 64.0, 26.0), "套用", c, Act::Slot(i, false)); }
            r.y += 38.0;
        }
        if self.undo.is_some() { r.btns(vec![("恢复到套用之前", g.accent, Act::Undo)]); }
        r.note("把现在的全部设置存成方案，随时切换");
    }

    fn tab_island(&self, r: &mut Rows, p: &Popup) {
        r.y += 4.0;
        r.flip("显示灵动岛", "island");
        if !self.cfg.island { return; }
        r.head("外观与交互");
        r.pick("形状", "isle_shape", &["贴边刘海", "悬浮胶囊"]);
        r.pick("融入顶栏", "isle_blend", &["自动", "独立深色", "总是融入"]);
        r.pick("底色", "isle_look", &["纯黑", "半透明", "跟随封面"]);
        r.pick("展开宽度", "isle_size", &["默认", "较宽", "较窄"]);
        r.switch("点击展开", "关闭时鼠标停在岛上自动展开", self.cfg.isle_press, Act::Toggle("isle_press"));
        r.flip("展开回弹动画", "isle_bounce");
        r.head("空闲时显示");
        r.switch("平常也显示", "关闭后空闲时只留屏幕上沿一条细线", self.cfg.isle_idle, Act::Toggle("isle_idle"));
        if self.cfg.isle_idle {
            let slots = ["无", "时钟", "日期", "天气", "CPU", "内存", "电量"];
            r.cycle("左侧内容", "isle_left", &slots);
            r.cycle("右侧内容", "isle_right", &slots);
            if self.cfg.isle_left == 3 || self.cfg.isle_right == 3 {
                r.field("天气城市", &self.cfg.isle_city, p.focus == Some("isle_city"), Act::Focus("isle_city"));
                r.note("按回车或点别处保存，天气数据来自 Open-Meteo");
            }
        }
        r.head("正在播放");
        r.pick("胶囊显示", "isle_show", &["实时歌词", "歌名与歌手", "仅歌名"]);
        r.pick("展开歌词行数", "isle_lines", &["0 行", "1 行", "2 行", "3 行", "4 行", "5 行"]);
        r.flip("专辑封面", "isle_cover");
        r.flip("跳动音柱", "isle_anim");
        r.flip("联网匹配歌词", "isle_lyrics");
        r.head("提示与记录");
        r.flip("音量调节", "isle_volume");
        r.flip("电源与充电", "isle_power");
        r.flip("低电量提醒", "isle_low");
        r.flip("切换音频输出", "isle_device");
        r.flip("网络状态变化", "isle_net");
        r.flip("大写锁定开关", "isle_lock");
        r.flip("勿扰开关提示", "isle_dnd");
        r.flip("麦克风与摄像头使用中", "isle_mic");
        r.flip("应用进度（下载与安装）", "isle_jobs");
        r.flip("系统通知并入灵动岛", "isle_note");
        r.flip("复制网址快捷打开", "isle_clip");
        r.flip("剪贴板历史", "isle_hist");
    }

    fn tab_icons(&self, r: &mut Rows) {
        let g = r.g;
        r.head("内置图标");
        let bin = |t: &str| self.icons.get(t, t, 0, 96);
        for (k, name) in [("#prefs", "DeskGlaze 设置"), ("#apps", "应用程序按钮、开始按钮"), ("#logo", "顶栏左上角标志"), ("#control", "控制中心"), ("#bell", "通知铃铛"), ("#bin", "回收站（空）"), ("#bin1", "回收站（有内容）")] {
            let set = self.cfg.image(k).is_some();
            let y = r.y;
            r.icon(name, k, set, |g, q| {
                if let Some(b) = self.builtin(k) { return g.image(&b, q, 1.0); }
                match k {
                    "#prefs" => crate::dock::prefs_icon(g, q),
                    "#apps" => crate::dock::apps_icon(g, q),
                    "#logo" => crate::bar::logo(g, self.cfg.logo, q.x + q.w / 2.0, q.y + q.h / 2.0, g.fg(), 1.3),
                    "#control" => g.glyph(0xE9E9, q, 18.0, g.fg()),
                    "#bell" => g.glyph(0xEA8F, q, 18.0, g.fg()),
                    _ => if let Some(b) = bin(if k == "#bin" { "bin:0" } else { "bin:1" }) { g.image(&b, q, 1.0) },
                }
            });
            debug_assert!(r.y > y);
        }
        r.head("Dock 上的应用");
        for it in self.dock.items.iter().filter(|i| i.k == crate::dock::K::App) {
            r.icon(&it.name, &it.key, !it.icon.is_empty(), |g, q| if let Some(b) = self.icons.get(&it.icon_key(), if it.icon.is_empty() { &it.target } else { &it.icon }, it.wins.first().copied().unwrap_or(0), 96) { g.image(&b, q, 1.0) });
        }
        r.note("其他应用：在应用面板里右键，选「更换图标」。支持 png、jpg、webp、ico 和 exe");
        r.head("图标文件夹");
        let fg = g.fg();
        r.btns(vec![("打开图标文件夹", fg, Act::IconDir), ("重新载入", fg, Act::Reload), ("全部恢复默认", rgba(0xFF3B30, 1.0), Act::IconReset)]);
        r.note(&format!("放入与应用同名的图片（如「微信.png」或「chrome.png」）即自动使用，已找到 {} 个", self.pack.len()));
    }

    fn tab_control(&self, r: &mut Rows) {
        let g = r.g;
        for (kind, t) in [(0u8, "方块（一行两个）"), (1, "整行"), (2, "小按钮（一行五个）")] {
            r.head(t);
            // 已显示的按当前顺序在前，未显示的在后
            let all = (0..CTLS.len() as u8).filter(|i| CTLS[*i as usize].3 == kind);
            let shown = self.cfg.control.iter().copied().filter(|i| CTLS[*i as usize].3 == kind);
            for i in shown.chain(all.filter(|i| !self.cfg.control.contains(i))).collect::<Vec<_>>() {
                let (_, name, ic, _) = CTLS[i as usize];
                let on = self.cfg.control.contains(&i);
                let y = r.y;
                r.switch(&format!("        {name}"), "", on, Act::Ctl(i));
                g.glyph(ic, R::new(Rows::X, y, 22.0, 38.0), 15.0, if on { g.fg() } else { g.fg2() });
                if on {
                    for (k, (c, d)) in [(0xE70E, -1), (0xE70D, 1)].into_iter().enumerate() {
                        let q = R::new(Rows::R - 108.0 + k as f32 * 28.0, y + 6.0, 26.0, 26.0);
                        if r.over(q) { g.fill(q, 13.0, g.hover()); }
                        g.glyph(c, q, 10.0, g.fg2());
                        r.hit(q, Act::CtlMove(i, d));
                    }
                }
            }
        }
        r.btns(vec![("恢复默认", g.fg(), Act::CtlReset)]);
        r.note("「电池」「正在播放」「显示器亮度」只在有电池、有内容或显示器支持时出现");
    }

    fn tab_dock(&self, r: &mut Rows) {
        r.y += 4.0;
        r.flip("显示 Dock", "dock");
        if !self.cfg.dock { if !self.cfg.has("start") { r.note("没有 Dock 时，可在「顶栏 → 模块位置」里显示开始按钮和任务图标"); } return; }
        r.head("尺寸与位置");
        r.pick("屏幕位置", "dock_pos", &["底部", "左侧", "右侧"]);
        r.slide("图标大小", "icon", px);
        r.slide("图标间距", "gap", px);
        r.slide("最小宽度", "dock_w", |v| if v == 0.0 { "自动".into() } else { format!("{v:.0}%") });
        r.slide("额外高度", "dock_h", px);
        r.slide("离屏幕边缘", "margin", px);
        r.slide("圆角", "radius", |v| pc(v * 2.0));
        if self.cfg.dock_pos == 0 { r.pick("对齐", "align", &["靠左", "居中", "靠右"]); } else { r.pick("对齐", "align", &["靠上", "居中", "靠下"]); }
        r.head("行为");
        r.flip("鼠标经过时放大图标", "magnify");
        if self.cfg.magnify { r.slide("放大倍率", "mag_scale", |v| format!("{v:.2}x")); }
        r.flip("自动隐藏 Dock", "autohide");
        if self.cfg.autohide {
            r.pick("何时隐藏", "hide_when", &["总是", "窗口最大化或全屏时", "被窗口挡住时"]);
            r.note("隐藏后把鼠标移到屏幕边缘即可唤出");
        }
        r.flip("悬停显示窗口预览", "previews");
        r.flip("悬停显示名称", "labels");
        if !self.cfg.magnify { r.flip("鼠标经过时高亮图标背景", "hover_box"); }
        r.flip("启动时弹跳", "bounce");
        r.switch("点固定的文件夹时列出里面的内容", "关闭时直接打开文件夹", self.cfg.stack, Act::Toggle("stack"));
        r.flip("点击当前应用时最小化", "click_min");
        r.flip("滚轮切换同一应用的窗口", "wheel");
        r.pick("鼠标中键", "middle", &["新建窗口", "关闭窗口", "无"]);
        r.head("显示内容");
        r.flip("应用程序按钮", "apps_button");
        if self.cfg.apps_button { r.flip("应用程序按钮放在最后", "apps_end"); }
        r.flip("没在运行的应用变淡", "dim");
        r.flip("未固定但正在运行的应用", "show_running");
        r.flip("回收站", "show_bin");
        r.note("可以把应用、文件夹或网址快捷方式拖进 Dock 固定；右键固定项可更换图标");
    }

    fn tab_bar(&self, r: &mut Rows) {
        r.y += 4.0;
        r.flip("显示顶栏", "bar");
        if !self.cfg.bar { return; }
        r.pick("屏幕位置", "bar_pos", &["顶部", "底部（任务栏）"]);
        r.flip("窗口最大化或全屏时隐藏顶栏", "bar_autohide");
        if self.cfg.bar_autohide { r.note("最大化的窗口可以用满整块屏；还原、最小化或关闭后顶栏重新显示"); }
        if self.cfg.has("tasks") { r.flip("每个窗口一个带标题的按钮", "task_names"); r.note("任务图标和窗口按钮都可以按住左右拖动，调整先后"); }
        r.head("背景与颜色");
        r.pick("材质", "bar_style", &["跟随 Dock", "毛玻璃", "液态", "透明", "纯色"]);
        if self.cfg.bar_style != 0 { r.slide("底色浓度", "bar_alpha", pc); }
        r.pick("文字颜色", "bar_ink", &["自动", "浅色", "深色"]);
        r.pick("窗口最大化时", "bar_max", &["不变", "加深", "跟随窗口颜色", "黑色"]);
        r.note("透明时，文字按壁纸明暗自动变为黑色或白色。「不变」与 macOS 相同");
        r.head("当前用户");
        r.switch("在左上角显示登录的用户", "点一下可以锁屏、注销、关机", self.cfg.in_zones("user"), Act::Toggle("user"));
        if self.cfg.in_zones("user") { r.pick("显示", "bar_user", &["头像和名称", "只有头像", "只有名称"]); }
        r.head("操作");
        r.pick("滚轮", "bar_wheel", &["调音量", "切换虚拟桌面", "无"]);
        r.pick("双击空白处", "bar_dbl", &["无", "最大化或还原", "应用面板", "显示桌面"]);
        r.head("外形");
        r.flip("文字加粗", "bar_bold");
        r.slide("高度", "bar_h", px);
        r.slide("宽度", "bar_w", |v| format!("{v:.0}%"));
        r.slide("悬浮边距", "bar_gap", px);
        r.slide("圆角", "bar_radius", px);
        r.slide("文字大小", "bar_font", px);
        r.slide("图标大小", "bar_icon", px);
        r.head("模块位置（箭头调整先后）");
        let g = r.g;
        for (i, (_, name)) in MODS.iter().enumerate() {
            let m = i as u8;
            let z = self.cfg.zone_of(m);
            r.row();
            if z < 3 {
                for (k, (c, d)) in [(0xE76B, -1), (0xE76C, 1)].into_iter().enumerate() {
                    let q = R::new(CX + 164.0 + k as f32 * 28.0, r.y + 6.0, 26.0, 26.0);
                    if r.over(q) { g.fill(q, 13.0, g.hover()); }
                    g.glyph(c, q, 10.0, g.fg2());
                    r.hit(q, Act::Shift(m, d));
                }
            }
            r.seg(name, CX + 232.0, &["左", "中", "右", "隐藏"], Some(z), |k| Act::Place(m, k));
        }
        r.head("时间");
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        let base = self.cfg.clock.replace(":ss", "");
        let cw = (W - 36.0 - 16.0) / 3.0;
        for (i, f) in CLOCKS.into_iter().enumerate() {
            let q = R::new(CX + 18.0 + (i % 3) as f32 * (cw + 8.0), r.y + (i / 3) as f32 * 36.0, cw, 30.0);
            if base == f { g.stroke(q.inset(-1.0), 16.0, g.accent, 1.8); }
            r.btn(q, &fmt_time(f, &t), g.fg(), Act::ClockFmt(f));
        }
        r.y += 78.0;
        r.switch("显示秒", "每秒重绘一次顶栏，关闭更省电", self.cfg.secs(), Act::Toggle("secs"));
        r.note("想把顶栏分成几块胶囊，见「风格 → 边缘」");
        r.note("想要别的格式：在配置文件里改 clock=，例如 yyyy/MM/dd ddd HH:mm");
        r.head("图标");
        r.pick("左上角标志", "logo", &["四格", "圆环", "横线", "星星", "九点", "圆圈"]);
        r.flip("电池", "st_battery");
        if self.cfg.st_battery { r.flip("在电池旁显示电量百分比", "st_percent"); }
        r.flip("网络", "st_net");
        r.flip("音量", "st_volume");
        r.flip("控制中心", "st_control");
        r.head("托盘图标");
        let ic = tray::snap(|_| true);
        let (show, rest) = self.cfg.tray_split(&ic);
        let mut all = [show.clone(), rest].concat();
        all.sort();
        for &n in &all {
            let i = &ic[n];
            let y = r.y;
            r.switch(&format!("        {}", tray::label(i, &ic)), "", show.contains(&n), Act::TrayKeep(self.cfg.tray_key(i, &ic), !show.contains(&n)));
            if let Some(Some(b)) = self.bar.tray.borrow().get(&i.rev) { r.g.image(b, R::new(Rows::X, y + 10.0, 18.0, 18.0), 1.0); }
        }
        r.slide("自动显示的上限", "tray_max", px);
        if !self.cfg.trays.is_empty() { let fg = r.g.fg(); r.btns(vec![("全部恢复自动", fg, Act::TrayAuto)]); }
        r.note("打开的常驻顶栏，关掉的收进「更多」；没动过的按上限自动安排");
        if all.iter().any(|&n| tray::twin(&ic[n], &ic)) { r.note("括号里是同一程序的第几个图标，可以分开设置；程序重启后补回原来的号"); }
    }

    fn tab_panel(&self, r: &mut Rows) {
        let auto = |v: f32| if v == 0.0 { "自动".into() } else { px(v) };
        r.head("顶栏弹出的面板与菜单");
        r.pick("材质", "panel_style", &["跟随 Dock", "毛玻璃", "液态", "透明", "纯色"]);
        if self.cfg.panel_style != 0 { r.slide("底色浓度", "panel_alpha", pc); }
        r.slide("圆角", "panel_radius", auto);
        r.note("用于控制中心、通知中心、日历、托盘、右键菜单和通知横幅");
        r.head("应用面板");
        let g = r.g;
        // 样式多，用两排按钮
        r.end();
        let bw = (W - 36.0 - 24.0) / 4.0;
        for (i, n) in crate::launcher::VIEWS.iter().enumerate() {
            let q = R::new(CX + 18.0 + (i % 4) as f32 * (bw + 8.0), r.y + (i / 4) as f32 * 38.0, bw, 30.0);
            if self.cfg.apps_view == i as u8 { g.stroke(q.inset(-1.0), 16.0, g.accent, 1.8); }
            r.btn(q, n, g.fg(), Act::Pick("apps_view", i as u8));
        }
        r.y += 84.0;
        r.note("也可以点应用面板搜索框旁的按钮随时切换");
        r.pick("材质", "apps_style", &["跟随面板", "毛玻璃", "液态", "透明", "纯色"]);
        if self.cfg.apps_style != 0 { r.slide("底色浓度", "apps_alpha", pc); }
        if self.cfg.apps_view != 2 { r.slide("圆角", "apps_radius", auto); }
        if matches!(self.cfg.apps_view, 0 | 1) {
            r.slide("宽度", "apps_w", px);
            r.slide("高度", "apps_h", px);
        }
        if matches!(self.cfg.apps_view, 0 | 2) {
            r.slide("图标大小", "apps_icon", px);
            r.flip("显示应用名称", "apps_names");
        }
        r.head("应用面板的内容");
        r.pick("悬浮动画", "apps_fx", &["放大", "上浮", "弹跳", "仅高亮"]);
        r.pick("默认分类", "apps_tab", &["常用", "全部", "字母", "类型"]);
        r.flip("列出系统管理工具（关闭时仍可搜到）", "apps_tools");
        r.flip("列出卸载程序、帮助文档和网址", "apps_junk");
        if !self.cfg.hidden.is_empty() { let fg = r.g.fg(); r.btns(vec![(&format!("恢复 {} 个已隐藏的应用", self.cfg.hidden.len()), fg, Act::AppsUnhide)]); }
        r.note("右键应用可以更改分类或不在面板中显示");
    }

    fn tab_note(&self, r: &mut Rows) {
        r.head("横幅");
        r.flip("用 Dock 样式显示通知", "own_toasts");
        r.flip("勿扰（不弹横幅，仍保留在通知列表）", "dnd");
        r.pick("位置", "toast_pos", &["右上", "中上", "左上", "右下"]);
        r.slide("停留时间", "toast_secs", |v| format!("{v:.0} 秒"));
        if !notify::allowed() { r.note("还需要在 Windows 隐私设置中授权，未授权时使用系统通知"); }
        r.head("聊天软件");
        r.switch("图标闪烁时提醒有新消息", "微信、飞书等不发系统通知的应用，会弹横幅并记入通知中心，但看不到内容", self.cfg.tray_notes, Act::Toggle("tray_notes"));
        r.note("点顶栏的铃铛打开通知中心；没看到铃铛时，在「顶栏 → 模块位置」中打开");
    }

    /// 多显示器：每块屏各自开关顶栏、Dock
    fn sec_screens(&self, r: &mut Rows) {
        let all = crate::view::displays();
        if all.len() < 2 { return; }
        r.head("显示器");
        let c = &self.cfg;
        for (n, i) in all.iter().enumerate() {
            let t = format!("显示器 {}（{}{}×{}）", n + 1, if i.primary { "主屏 " } else { "" }, i.rect.right - i.rect.left, i.rect.bottom - i.rect.top);
            let (b, d) = c.on_screen(&i.id);
            r.switch(&format!("{t}显示顶栏"), "", c.bar && b, Act::Screen(i.id.clone(), false));
            r.switch(&format!("{t}显示 Dock"), "", c.dock && d, Act::Screen(i.id.clone(), true));
        }
        let names: Vec<String> = std::iter::once("跟随主屏".to_string()).chain((1..=all.len()).map(|n| format!("显示器 {n}"))).collect();
        let cur = if c.home.is_empty() { Some(0) } else { all.iter().position(|i| i.id == c.home).map(|i| i + 1) };
        r.seg("托盘、灵动岛和通知", Rows::L, &names.iter().map(String::as_str).collect::<Vec<_>>(), cur, |k| Act::Home(k.checked_sub(1).map(|k| all[k].id.clone()).unwrap_or_default()));
        r.switch("只显示本屏的窗口", "关闭后，每块屏的 Dock 和任务图标都列出全部窗口", c.wins_here, Act::Toggle("wins_here"));
        r.note("某块屏既没有 Dock 也没有任务图标时，那里的窗口会列在别的屏上");
    }

    fn tab_sys(&self, r: &mut Rows) {
        r.head("系统");
        r.flip("隐藏系统任务栏", "hide_taskbar");
        r.flip("接管托盘图标", "tray_host");
        r.switch("允许控制管理员窗口", "最小化、关闭以管理员身份运行的窗口，首次开启需确认一次", self.cfg.admin, Act::Toggle("admin"));
        if !self.cfg.admin && crate::admin::installed() {
            let (fg, me) = (r.g.fg(), std::env::current_exe().unwrap_or_default().to_string_lossy().to_string());
            r.btns(vec![("移除管理员助手", fg, Act::Launch(me, "--admin-remove".into()))]);
        }
        r.switch("登录时自动启动", "", sys::autostart(), Act::Toggle("autostart"));
        r.head("窗口动画");
        r.switch("神奇效果", "打开、关闭、最小化、还原窗口时，从 Dock 图标展开或收进去", self.cfg.genie, Act::Toggle("genie"));
        r.switch("拖动窗口时晃动", "窗口像果冻一样跟着鼠标摆动", self.cfg.wobble, Act::Toggle("wobble"));
        r.slide("动画快慢", "speed", |v| format!("{v:.1}x"));
        self.sec_screens(r);
        r.head("触发角");
        for (t, k) in [("左上角", "hot_a"), ("右上角", "hot_b"), ("左下角", "hot_c"), ("右下角", "hot_d")] { r.cycle(t, k, &crate::app::CORNERS); }
        r.note("鼠标停在屏幕角落约 0.2 秒后触发；全屏或按着鼠标时不触发");
        r.head("快捷键");
        let key = self.cfg.apps_key();
        r.seg("打开应用列表", CX + 140.0, &APP_KEYS.map(|k| k.0), APP_KEYS.iter().position(|k| k.1 == key), |i| Act::AppsKey(APP_KEYS[i].1));
        if !self.hot_bad.is_empty() { r.note(&format!("被其他程序占用或无法识别：{}", self.hot_bad.join("、"))); }
        r.note("更多快捷键可写在配置文件里，例如 hotkey=ctrl+alt+t|wt.exe");
        r.head("配置");
        let (fg, red) = (r.g.fg(), rgba(0xFF3B30, 1.0));
        let ini = dir().join("config.ini").to_string_lossy().to_string();
        r.btns(vec![("编辑配置文件", fg, Act::Launch("notepad.exe".into(), format!("\"{ini}\""))), ("重新载入", fg, Act::Reload)]);
        r.btns(vec![("退出并恢复系统任务栏", red, Act::Quit)]);
        r.note(&format!("当前占用私有内存 {} MB", crate::sys::private_bytes() >> 20));
    }

    // ---------- 窗口 ----------

    /// 在设置窗口的上下文中执行：弹出面板的代码都围绕 self.pop，临时把设置窗口换进去
    pub fn in_prefs(&mut self, f: impl FnOnce(&mut Self)) {
        std::mem::swap(&mut self.pop, &mut self.prefs);
        f(self);
        std::mem::swap(&mut self.pop, &mut self.prefs);
    }
    pub fn is_prefs(&self, h: isize) -> bool { self.prefs.as_ref().is_some_and(|p| p.surf.hwnd.0 as isize == h) }
    pub fn prefs_mut(&mut self) -> Option<&mut Popup> { if matches!(self.pop, Some(Popup { kind: Kind::Settings, .. })) { self.pop.as_mut() } else { self.prefs.as_mut().filter(|p| matches!(p.kind, Kind::Settings)) } }

    /// 打开、还原或切到前台
    pub fn open_prefs(&mut self) {
        // 设置窗口只在主位的屏上
        if self.away() { return self.home(|a| a.open_prefs()); }
        if self.prefs.is_none() {
            let Ok(s) = self.prefs_surf() else { return };
            self.prefs = Some(Popup::new(Kind::Settings, s, At::Center));
        }
        if let Some(p) = &mut self.prefs { p.min = false; }
        self.draw_prefs();
        if let Some(p) = &self.prefs {
            p.surf.raise();
            #[cfg(not(feature = "shot"))]
            unsafe { let _ = SetForegroundWindow(p.surf.hwnd); }
        }
        self.sync_dock();
    }
    fn prefs_surf(&self) -> windows::core::Result<Surface> {
        let s = Surface::plain(&self.g, SURF_CLASS, self.scale)?;
        s.normal();
        unsafe { let _ = ImmAssociateContextEx(s.hwnd, Default::default(), 0); }
        Ok(s)
    }
    /// 毛玻璃开关变化后换一个新的窗口表面
    pub fn prefs_rebuild(&mut self) {
        if self.prefs_mut().is_none() { return; }
        let Ok(s) = self.prefs_surf() else { return };
        if let Some(p) = self.prefs_mut() { p.surf = s; }
    }
    /// Dock 上的设置图标：前台时最小化，否则打开
    pub fn prefs_click(&mut self) {
        if self.away() { return self.home(|a| a.prefs_click()); }
        let front = unsafe { GetForegroundWindow() };
        match &mut self.prefs {
            Some(p) if !p.min && p.surf.hwnd == front && self.cfg.click_min => { p.min = true; p.surf.show(false); self.dock.dirty = true; }
            _ => self.open_prefs(),
        }
    }
    fn win(&mut self, k: u8) {
        self.commit();
        let Some(p) = &mut self.pop else { return };
        match k {
            0 => { self.pop = None; self.sync_dock(); }
            1 => { p.min = true; p.surf.show(false); self.dock.dirty = true; }
            _ => {
                p.zoom ^= true;
                p.scroll = 0.0;
                if p.zoom {
                    p.back = p.at;
                    p.at = At::Free((p.surf.x - self.screen.left) as f32 / self.scale + M, self.cfg.bar_top() + 6.0);
                } else { p.at = p.back; }
                self.draw_pop();
            }
        }
    }
    /// 文字输入结束，保存并让插件用上新值
    pub fn commit(&mut self) {
        let Some(p) = self.prefs_mut() else { return };
        if p.focus.take().is_none() { return; }
        unsafe { let _ = ImmAssociateContextEx(p.surf.hwnd, Default::default(), 0); }
        let c = self.cfg.clone();
        self.apply(&c);
    }
    /// 编辑当前文本框
    pub fn edit(&mut self, f: impl FnOnce(&mut String)) {
        let Some(p) = self.prefs_mut() else { return };
        if p.focus != Some("isle_city") { return; }
        let mut v = self.cfg.isle_city.clone();
        f(&mut v);
        self.cfg.isle_city = v.chars().filter(|c| !c.is_control()).take(80).collect();
        self.draw_pop();
    }

    // ---------- 修改 ----------

    pub fn flip(&mut self, k: &str) {
        let old = self.cfg.clone();
        match k {
            "dnd" => { self.cfg.dnd ^= true; self.isle_dnd(); }
            "autostart" => sys::set_autostart(!sys::autostart()),
            "user" => self.cfg.flip_user(),
            "secs" => { let v = !self.cfg.secs(); self.cfg.set_secs(v); }
            _ => if let Some(b) = self.cfg.flag(k) { *b ^= true },
        }
        self.apply(&old);
    }

    pub fn setting(&mut self, a: Act) {
        self.glide.wheel.set(None);
        let old = self.cfg.clone();
        match a {
            Act::Win(k) => return self.win(k),
            Act::Tab(i) => {
                if let Some(p) = self.prefs_mut() { (p.tab, p.scroll, p.focus) = (i.min(SYS), 0.0, None); }
                return self.draw_pop();
            }
            Act::Focus(k) => {
                if let Some(p) = self.prefs_mut() {
                    p.focus = Some(k);
                    unsafe { let _ = ImmAssociateContextEx(p.surf.hwnd, Default::default(), windows::Win32::UI::Input::Ime::IACE_DEFAULT); }
                }
                return self.draw_pop();
            }
            Act::Reload => return self.reload(),
            Act::Pick(k, i) => {
                if k == "palette" { self.cfg.set_pal(i); } else if let Some((v, _)) = self.cfg.pick(k) { *v = i; }
                // 换材质时给一个合适的起始浓度，之后可再细调
                let a = |s: u8| match s { LIQUID => 0.24, CLEAR => 0.0, SOLID => 1.0, _ => 0.42 };
                if k == "style" { self.cfg.alpha = a(i); self.cfg.blur = 1.0; }
                let b = |s: u8| match s { LIQUID => 0.70, CLEAR => 0.45, SOLID => 1.0, _ => 0.80 };
                if k == "panel_style" && i > 0 { self.cfg.panel_alpha = b(i - 1); }
                if k == "apps_view" { if let Some(p) = self.prefs.as_mut().filter(|p| matches!(p.kind, Kind::Apps)) { (p.tab, p.scroll) = (0, 0.0); } }
                if k == "apps_style" && i > 0 { self.cfg.apps_alpha = b(i - 1); }
                if k == "bar_style" && i > 0 { self.cfg.bar_alpha = a(i - 1); }
            }
            Act::Ctl(i) => self.cfg.ctl_flip(i),
            Act::CtlMove(i, d) => {
                // 只和同形状的相邻模块交换
                let kind = CTLS[i as usize].3;
                let v: Vec<u8> = self.cfg.control.iter().copied().filter(|x| CTLS[*x as usize].3 == kind).collect();
                let to = v.iter().position(|x| *x == i).and_then(|p| v.get((p as i32 + d) as usize)).copied();
                let at = |c: &Config, x: u8| c.control.iter().position(|y| *y == x);
                if let (Some(a), Some(b)) = (at(&self.cfg, i), to.and_then(|t| at(&self.cfg, t))) { self.cfg.control.swap(a, b); }
            }
            Act::Screen(id, dock) => { let all: Vec<String> = crate::view::displays().into_iter().map(|i| i.id).collect(); self.cfg.flip_screen(&id, dock, &all); }
            Act::Home(id) => self.cfg.home = id,
            Act::CtlReset => self.cfg.ctl_reset(),
            Act::Undo => if let Some(u) = self.undo.take() { self.cfg = u; },
            Act::IconReset => { self.cfg.icons.clear(); self.cfg.pins.iter_mut().for_each(|p| p.icon.clear()); }
            Act::AppsUnhide => self.cfg.hidden.clear(),
            Act::Accent(u32::MAX) => self.cfg.accent_auto = true,
            Act::Accent(c) => (self.cfg.accent, self.cfg.accent_auto) = (c, false),
            Act::Slot(i, true) => { let _ = std::fs::write(slot(i), self.cfg.text()); return self.draw_pop(); }
            Act::Slot(i, false) => {
                let Ok(s) = std::fs::read_to_string(slot(i)) else { return };
                if self.undo.is_none() { self.undo = Some(old.clone()); }
                self.cfg = Config::parse(&s);
                // 显示器的安排跟着电脑走，不跟方案走
                (self.cfg.screens, self.cfg.home) = (old.screens.clone(), old.home.clone());
            }
            Act::ClockFmt(f) => { let s = self.cfg.secs(); self.cfg.clock = f.into(); self.cfg.set_secs(s); }
            Act::AppsKey(k) => {
                self.cfg.hotkeys.retain(|h| h.target != ":apps");
                if !k.is_empty() { self.cfg.hotkeys.push(Hotkey { keys: k.into(), target: ":apps".into(), args: String::new() }); }
            }
            Act::Place(m, z) => self.cfg.place(m, z),
            Act::Shift(m, d) => self.cfg.shift(m, d),
            _ => return,
        }
        self.apply(&old);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn palettes() {
        let mut o = Opts::default();
        o.set_pal(1);
        assert_eq!((o.palette, o.accent), (1, crate::config::PALS[1].accent));
        o.set_pal(0);
        assert_eq!(o, Opts::default());
        // 自己挑过的强调色，回到默认配色时保留
        o.set_pal(1);
        o.accent = 0x123456;
        o.set_pal(0);
        assert_eq!((o.palette, o.accent), (0, 0x123456));
        // 文字与底色要有足够对比
        let lum = |c: u32| { let f = |v: u32| { let v = (v & 255) as f32 / 255.0; if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } }; 0.2126 * f(c >> 16) + 0.7152 * f(c >> 8) + 0.0722 * f(c) };
        for p in &crate::config::PALS { for (b, t) in [p.dark, p.light] { let (b, t) = (lum(b), lum(t)); let k = (b.max(t) + 0.05) / (b.min(t) + 0.05); assert!(k > 4.4, "{} {k:.1}", p.name); } }
    }
    #[test]
    fn user_place() {
        let mut c = Config::default();
        let left = c.zones[0].clone();
        c.flip_user();
        assert_eq!(c.zones[0][..2], [0, 11]);
        assert_eq!(Config::parse(&c.text()).zones, c.zones);
        c.flip_user();
        assert_eq!(c.zones[0], left);
    }
}
