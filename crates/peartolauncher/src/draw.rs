use crate::workspace::wide;
use std::{
    cell::RefCell,
    collections::HashMap,
    path::{Path, PathBuf},
    ptr::null_mut,
    sync::OnceLock,
};
use windows_sys::Win32::{Foundation::RECT, Graphics::Gdi::*};

pub const BG: u32 = 0x101010;
pub const SIDE: u32 = 0x101010;
pub const PANEL: u32 = 0x151515;
pub const LINE: u32 = 0x343434;
pub const WHITE: u32 = 0xf3f3f3;
pub const MUTED: u32 = 0xbdbdbd;
pub const FAINT: u32 = 0x999999;
pub const ACCENT: u32 = 0xf3f3f3;
pub const GREEN: u32 = 0x8bd4a8;

#[derive(Clone, Copy)]
pub enum AccountIcon {
    ChatGpt,
    Claude,
    Grok,
    Higgsfield,
}

const ACCOUNT_ICONS: [&[u8]; 4] = [
    include_bytes!("../../../assets/account-icons/chatgpt.webp"),
    include_bytes!("../../../assets/account-icons/claude.webp"),
    include_bytes!("../../../assets/account-icons/grok.webp"),
    include_bytes!("../../../assets/account-icons/higgsfield.webp"),
];

pub fn color(rgb: u32) -> u32 {
    ((rgb & 0xff) << 16) | (rgb & 0xff00) | ((rgb >> 16) & 0xff)
}
pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}
pub fn contains(r: RECT, x: i32, y: i32) -> bool {
    x >= r.left && x < r.right && y >= r.top && y < r.bottom
}

pub struct Canvas {
    pub dc: HDC,
    fonts: [HFONT; 8],
}
impl Canvas {
    pub fn new(dc: HDC) -> Self {
        let font_specs = [
            (12, 400),
            (14, 400),
            (13, 600),
            (16, 600),
            (21, 600),
            (37, 650),
            (16, 400),
            (13, 400),
        ];
        let fonts: [HFONT; 8] = std::array::from_fn(|i| unsafe {
            let (sz, w) = font_specs[i];
            CreateFontW(
                -sz,
                0,
                0,
                0,
                w,
                0,
                0,
                0,
                1,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                wide(if i == 7 { "Consolas" } else { "Segoe UI" }).as_ptr(),
            )
        });
        unsafe {
            SetBkMode(dc, TRANSPARENT as i32);
        }
        Self { dc, fonts }
    }
    pub fn fill(&self, r: RECT, c: u32) {
        unsafe {
            let brush = CreateSolidBrush(color(c));
            FillRect(self.dc, &r, brush);
            DeleteObject(brush);
        }
    }
    pub fn shape(&self, r: RECT, radius: i32, fill: u32, line: u32) {
        unsafe {
            let brush = CreateSolidBrush(color(fill));
            let pen = CreatePen(PS_SOLID, 1, color(line));
            let old_b = SelectObject(self.dc, brush);
            let old_p = SelectObject(self.dc, pen);
            RoundRect(self.dc, r.left, r.top, r.right, r.bottom, radius, radius);
            SelectObject(self.dc, old_b);
            SelectObject(self.dc, old_p);
            DeleteObject(brush);
            DeleteObject(pen);
        }
    }
    pub fn text(&self, value: &str, mut r: RECT, font: usize, c: u32, flags: u32) {
        let mut data = wide(value);
        unsafe {
            let old = SelectObject(self.dc, self.fonts[font]);
            SetTextColor(self.dc, color(c));
            DrawTextW(self.dc, data.as_mut_ptr(), -1, &mut r, flags | DT_NOPREFIX);
            SelectObject(self.dc, old);
        }
    }
    pub fn label(&self, value: &str, x: i32, y: i32, w: i32, h: i32, font: usize, c: u32) {
        self.text(
            value,
            rect(x, y, w, h),
            font,
            c,
            DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }
    pub fn log_edges(&self, value: &str, start: usize) -> Vec<(usize, i32)> {
        let units: Vec<u16> = value.encode_utf16().collect();
        let mut widths = vec![0i32; units.len()];
        let mut extent = windows_sys::Win32::Foundation::SIZE::default();
        let ok = if units.is_empty() { true } else { unsafe {
            let old = SelectObject(self.dc, self.fonts[7]);
            let ok = GetTextExtentExPointW(self.dc, units.as_ptr(), units.len() as i32,
                i32::MAX, null_mut(), widths.as_mut_ptr(), &mut extent) != 0;
            SelectObject(self.dc, old);
            ok
        }};
        let mut edges = vec![(start,0)];
        let mut n = 0;
        for (byte,ch) in value.char_indices() {
            n += ch.len_utf16();
            let x = if ok { widths[n-1] } else { edges.len() as i32 * 8 };
            edges.push((start+byte+ch.len_utf8(),x));
        }
        edges
    }
    pub fn center(&self, value: &str, r: RECT, font: usize, c: u32) {
        self.text(
            value,
            r,
            font,
            c,
            DT_CENTER | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS,
        );
    }
    pub fn text_width(&self, value: &str, font: usize) -> i32 {
        let data = wide(value);
        let mut extent = windows_sys::Win32::Foundation::SIZE::default();
        unsafe {
            let old = SelectObject(self.dc, self.fonts[font]);
            let ok = GetTextExtentPoint32W(self.dc, data.as_ptr(), (data.len() - 1) as i32, &mut extent);
            SelectObject(self.dc, old);
            if ok == 0 { i32::MAX } else { extent.cx }
        }
    }
    pub fn line(&self, x: i32, y: i32, x2: i32, y2: i32, c: u32) {
        unsafe {
            let pen = CreatePen(PS_SOLID, 1, color(c));
            let old = SelectObject(self.dc, pen);
            MoveToEx(self.dc, x, y, null_mut());
            LineTo(self.dc, x2, y2);
            SelectObject(self.dc, old);
            DeleteObject(pen);
        }
    }
    pub fn spinner(&self, cx: i32, cy: i32, size: i32, frame: usize, ink: u32, matte: u32) {
        const SPOKES: usize = 8;
        let radius = (size as f32 * 0.42).max(2.0);
        let inner = radius * 0.42;
        for spoke in 0..SPOKES {
            let angle = std::f32::consts::TAU * spoke as f32 / SPOKES as f32;
            let age = (spoke + SPOKES - frame % SPOKES) % SPOKES;
            let weight = 48 + (SPOKES - 1 - age) as u32 * 29;
            let mut shade = 0;
            for shift in [0, 8, 16] {
                let foreground = (ink >> shift) & 0xff;
                let background = (matte >> shift) & 0xff;
                let value = (background * (255 - weight) + foreground * weight + 127) / 255;
                shade |= value << shift;
            }
            self.line(
                (cx as f32 + angle.cos() * inner).round() as i32,
                (cy as f32 + angle.sin() * inner).round() as i32,
                (cx as f32 + angle.cos() * radius).round() as i32,
                (cy as f32 + angle.sin() * radius).round() as i32,
                shade,
            );
        }
    }
    /// Font-independent outline icons, with antialiased monochrome strokes.
    pub fn nav_icon(&self, index: usize, cx: i32, cy: i32, size: i32, ink: u32, matte: u32) {
        const N: usize = 24;
        type Path = &'static [(f32, f32)];
        const PATHS: &[&[Path]] = &[
            // Catalog: four rounded-stroke tiles.
            &[&[(4.,4.),(10.,4.),(10.,10.),(4.,10.),(4.,4.)],
              &[(14.,4.),(20.,4.),(20.,10.),(14.,10.),(14.,4.)],
              &[(4.,14.),(10.,14.),(10.,20.),(4.,20.),(4.,14.)],
              &[(14.,14.),(20.,14.),(20.,20.),(14.,20.),(14.,14.)]],
            // Activity: pulse, distinct from the download indicator.
            &[&[(3.,12.),(7.,12.),(10.,5.),(14.,19.),(17.,12.),(21.,12.)]],
            // Log: document with three text lines.
            &[&[(5.,3.),(14.,3.),(19.,8.),(19.,21.),(5.,21.),(5.,3.)],
              &[(14.,3.),(14.,8.),(19.,8.)],&[(8.,11.),(16.,11.)],
              &[(8.,14.),(16.,14.)],&[(8.,17.),(14.,17.)]],
            // Account: user silhouette.
            &[&[(12.,3.),(15.,4.),(16.,7.),(15.,10.),(12.,11.),(9.,10.),(8.,7.),(9.,4.),(12.,3.)],
              &[(4.,21.),(4.,18.),(6.,15.),(9.,14.),(15.,14.),(18.,15.),(20.,18.),(20.,21.)]],
            // Download: arrow into a tray.
            &[&[(12.,3.),(12.,15.)],&[(7.,10.),(12.,15.),(17.,10.)],
              &[(4.,16.),(4.,20.),(20.,20.),(20.,16.)]],
        ];
        static MASKS: std::sync::OnceLock<[[u8; N*N]; 5]> = std::sync::OnceLock::new();
        let masks = MASKS.get_or_init(|| std::array::from_fn(|i| {
            std::array::from_fn(|p| {
                let x = (p % N) as f32 + 0.5;
                let y = (p / N) as f32 + 0.5;
                let mut distance = f32::INFINITY;
                for path in PATHS[i] {
                    for segment in path.windows(2) {
                        let (ax, ay) = segment[0];
                        let (bx, by) = segment[1];
                        let (dx, dy) = (bx-ax, by-ay);
                        let t = (((x-ax)*dx+(y-ay)*dy)/(dx*dx+dy*dy)).clamp(0.,1.);
                        distance = distance.min(((x-ax-t*dx).powi(2)+(y-ay-t*dy).powi(2)).sqrt());
                    }
                }
                ((1.5-distance).clamp(0.,1.)*255.).round() as u8
            })
        }));
        let Some(mask) = masks.get(index) else { return; };
        let mut pixels = [0u8; N*N*4];
        for (p, &alpha) in mask.iter().enumerate() {
            let a = u32::from(alpha);
            for channel in 0..3 {
                let shift = channel*8;
                let fg = (ink >> shift) & 255;
                let bg = (matte >> shift) & 255;
                pixels[p*4+channel] = ((fg*a+bg*(255-a)+127)/255) as u8;
            }
        }
        self.cover_bitmap(rect(cx-size/2,cy-size/2,size,size), &Bitmap {
            width: N as i32, height: N as i32, pixels: &pixels,
        });
    }
    pub fn clip(&self, r: RECT) -> i32 {
        unsafe {
            let saved = SaveDC(self.dc);
            IntersectClipRect(self.dc, r.left, r.top, r.right, r.bottom);
            saved
        }
    }
    pub fn shift_y(&self, dy: i32) {
        unsafe { OffsetViewportOrgEx(self.dc, 0, dy, null_mut()); }
    }
    pub fn restore(&self, saved: i32) {
        unsafe {
            RestoreDC(self.dc, saved);
        }
    }
    pub fn cover(&self, bounds: RECT, index: usize, label: &str) {
        let palettes = [
            (0x1a192e, 0x282544, 0x8274da),
            (0x122530, 0x183846, 0x55a8c5),
            (0x28201c, 0x3b2920, 0xc88d60),
            (0x241a29, 0x36253c, 0xb675af),
            (0x142924, 0x1a3d33, 0x61ab95),
            (0x202334, 0x292e46, 0x7c93dc),
        ];
        let (low, mid, hi) = palettes[index % palettes.len()];
        let w = bounds.right - bounds.left;
        let h = bounds.bottom - bounds.top;
        let (x, y) = (bounds.left, bounds.top);
        let saved = self.clip(bounds);
        for i in (0..w).step_by(4) {
            let mix = f64::from(i) / f64::from(w);
            let channel = |shift: u32| {
                let a = f64::from((low >> shift) & 255);
                let b = f64::from((mid >> shift) & 255);
                ((a + ((b - a) * mix)) as u32) << shift
            };
            self.fill(rect(x + i, y, 4, h), channel(16) | channel(8) | channel(0));
        }
        let cx = x + w * 3 / 4;
        let cy = y + h / 2;
        for j in -6..7 {
            for i in -8..9 {
                self.fill(rect(cx + i * 11, cy + j * 11, 1, 1), mid + 0x181818);
            }
        }
        match index % 3 {
            0 => {
                for j in 0..9 {
                    let o = j * 6;
                    let q = 22 + o;
                    let ink = if j % 3 == 0 { hi } else { mid + 0x2b2b2b };
                    self.line(cx - q, cy, cx, cy - q, ink);
                    self.line(cx, cy - q, cx + q, cy, ink);
                    self.line(cx + q, cy, cx, cy + q, ink);
                    self.line(cx, cy + q, cx - q, cy, ink);
                }
            }
            1 => {
                for row in 0..8 {
                    let wave = |i: i32| {
                        cy + row * 7 - 23
                            + (f64::from(i) * 0.11 + f64::from(row) * 0.32)
                                .sin()
                                .mul_add(10.0, 0.0) as i32
                    };
                    for col in (-66..68).step_by(3) {
                        self.line(
                            cx + col,
                            wave(col),
                            cx + col + 3,
                            wave(col + 3),
                            if row % 3 == 0 { hi } else { mid + 0x252525 },
                        );
                    }
                }
            }
            _ => {
                for row in 0..5 {
                    for col in 0..7 {
                        let size = 6 + ((row * 3 + col * 7) % 8);
                        self.shape(
                            rect(cx - 60 + col * 18, cy - 43 + row * 18, size, size),
                            3,
                            mid,
                            if (row + col) % 3 == 0 {
                                hi
                            } else {
                                mid + 0x252525
                            },
                        );
                    }
                }
            }
        }
        self.shape(rect(x + 12, y + h - 31, 96, 20), 9, low, mid + 0x181818);
        self.center(label, rect(x + 12, y + h - 31, 96, 20), 0, 0xdfe1ed);
        self.restore(saved);
    }

    pub fn catalog_cover(&self, bounds: RECT, index: usize, label: &str, id: &str, root: &Path) {
        let (cover, _) = catalog_art_files(id).unwrap_or(("", ""));
        if !draw_art(root, cover, None, |bitmap| {
            let (w, h) = fit_art(bounds.right - bounds.left, bounds.bottom - bounds.top, bitmap.width, bitmap.height);
            // Use subdued colors from the image edges rather than unrelated black pillars.
            let middle = (bounds.left + bounds.right) / 2;
            self.fill(rect(bounds.left,bounds.top,middle-bounds.left,bounds.bottom-bounds.top), edge_color(bitmap,false));
            self.fill(rect(middle,bounds.top,bounds.right-middle,bounds.bottom-bounds.top), edge_color(bitmap,true));
            self.cover_bitmap(rect(bounds.left + (bounds.right - bounds.left - w)/2,
                bounds.top + (bounds.bottom - bounds.top - h)/2, w, h), bitmap)
        }) {
            self.cover(bounds, index, label);
        }
    }

    /// The catalog identity is below the cover, beside the title.
    pub fn catalog_icon(&self, bounds: RECT, id: &str, root: &Path, matte: u32) -> bool {
        let (_, icon) = catalog_art_files(id).unwrap_or(("", ""));
        draw_art(root, icon, Some(matte), |bitmap| {
            let (width,height)=fit_art(bounds.right-bounds.left,bounds.bottom-bounds.top,bitmap.width,bitmap.height);
            self.cover_bitmap(rect(bounds.left+(bounds.right-bounds.left-width)/2,
                bounds.top+(bounds.bottom-bounds.top-height)/2,width,height),bitmap);
        })
    }

    pub fn account_icon(&self, bounds: RECT, icon: AccountIcon) {
        static ICONS: OnceLock<[Option<Artwork>; ACCOUNT_ICONS.len()]> = OnceLock::new();
        let images = ICONS.get_or_init(|| ACCOUNT_ICONS.map(|bytes| decode_art(bytes, Some(PANEL)).ok()));
        if let Some(image) = &images[icon as usize] {
            let width = bounds.right - bounds.left;
            let height = bounds.bottom - bounds.top;
            let (w, h) = fit_art(width, height, image.width, image.height);
            let image_bounds = rect(bounds.left + (width - w) / 2, bounds.top + (height - h) / 2, w, h);
            self.cover_bitmap(image_bounds, &Bitmap {
                width: image.width,
                height: image.height,
                pixels: &image.pixels,
            });
        }
    }

    /// Subtle native GDI overlay. The source is one opaque black pixel, scaled
    /// by AlphaBlend; no new runtime or persistent bitmap is required.
    pub fn dim(&self, bounds: RECT) {
        if let Some(source) = Surface::new(self.dc, 1, 1) {
            unsafe {
                PatBlt(source.dc,0,0,1,1,BLACKNESS);
                AlphaBlend(self.dc,bounds.left,bounds.top,bounds.right-bounds.left,
                    bounds.bottom-bounds.top,source.dc,0,0,1,1,
                    BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 125, AlphaFormat: 0 });
            }
        }
    }

    fn cover_bitmap(&self, bounds: RECT, bitmap: &Bitmap<'_>) {
        let w = bounds.right - bounds.left;
        let h = bounds.bottom - bounds.top;
        let scaled_h = (bitmap.height * w / bitmap.width).max(h);
        let scaled_w = (bitmap.width * scaled_h / bitmap.height).max(w);
        let saved = self.clip(bounds);
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: bitmap.width,
                biHeight: -bitmap.height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            SetStretchBltMode(self.dc, HALFTONE);
            StretchDIBits(
                self.dc,
                bounds.left - (scaled_w - w) / 2,
                bounds.top - (scaled_h - h) / 2,
                scaled_w,
                scaled_h,
                0,
                0,
                bitmap.width,
                bitmap.height,
                bitmap.pixels.as_ptr().cast(),
                &info,
                DIB_RGB_COLORS,
                SRCCOPY,
            );
        }
        self.restore(saved);
    }
}

// Sample a narrow edge band (BGRA) for a quiet, image-specific matte.
fn edge_color(bitmap: &Bitmap<'_>, right: bool) -> u32 {
    let width = bitmap.width.max(1) as usize;
    let height = bitmap.height.max(1) as usize;
    let x = if right { width-1 } else { 0 };
    let mut sums = [0u32;3]; let mut count=0u32;
    for y in (0..height).step_by((height/32).max(1)) {
        let offset = (y*width+x)*4;
        if let Some(pixel)=bitmap.pixels.get(offset..offset+3) {
            for i in 0..3 { sums[i] += u32::from(pixel[i]); }
            count+=1;
        }
    }
    if count==0 { return PANEL; }
    let channels = sums.map(|sum| (sum/count*55/100+10).min(255));
    (channels[2]<<16)|(channels[1]<<8)|channels[0]
}

// Keep the original artwork's aspect ratio. Integer arithmetic avoids oversized
// destination rectangles even for exceptionally wide or tall source images.
fn fit_art(w: i32, h: i32, bw: i32, bh: i32) -> (i32, i32) {
    let (w, h, bw, bh) = (w.max(1) as i64, h.max(1) as i64, bw.max(1) as i64, bh.max(1) as i64);
    if w * bh <= h * bw { (w as i32, (w * bh / bw).max(1) as i32) }
    else { ((h * bw / bh).max(1) as i32, h as i32) }
}

#[cfg(test)]
#[test]
fn catalog_art_fits_without_cropping() {
    assert_eq!(fit_art(330, 100, 1920, 1080), (177, 100));
    assert_eq!(fit_art(330, 100, 4000, 1000), (330, 82));
    assert_eq!(fit_art(120, 80, 100, 200), (40, 80));
}

fn catalog_art_files(id: &str) -> Option<(&'static str, &'static str)> {
    Some(match id {
        "comfyui-easy-install" | "comfyui-portable" => {
            ("comfyui.cover.webp", "comfyui.icon.webp")
        }
        "atomic-agent" => ("atomic-agent.cover.webp", "atomic-agent.icon.webp"),
        "llama-cpp-cuda-dflash2" => ("llama-cpp.cover.webp", "llama-cpp.icon.webp"),
        "n8n" => ("n8n.cover.webp", "n8n.icon.webp"),
        "llm-wiki" => ("llm-wiki.cover.webp", "llm-wiki.icon.webp"),
        "transcribr" | "transcribr-whisper-large-v3" => {
            ("transcribr.cover.webp", "transcribr.icon.webp")
        }
        "ai-toolkit-di-ostris" => ("ai-toolkit.cover.webp", "ai-toolkit.icon.webp"),
        "artcraft-suite" => ("artcraft-suite.cover.webp", "artcraft-suite.icon.webp"),
        "blender-mcp" => ("blender-mcp.cover.webp", "blender-mcp.icon.webp"),
        "bolt-diy" => ("bolt-diy.cover.webp", "bolt-diy.icon.webp"),
        "clm" => ("contrastive-lm.cover.webp", "contrastive-lm.icon.webp"),
        "deepseek-harness" => ("deepseek-harness.cover.webp", "deepseek-harness.icon.webp"),
        "flashvsr-v0-6" => ("flashvsr.cover.webp", "flashvsr.icon.webp"),
        "kimodo" => ("kimodo.cover.webp", "kimodo.icon.webp"),
        "minicpm-ocr" | "minicpm-ocr-1-0-q8-0-gguf" | "dspark-minicpm-ocr-1-0-q8-0-gguf" => {
            ("minicpm.cover.webp", "minicpm.icon.webp")
        }
        "minimax-h3-synctile" | "minimax-h3-easy" => {
            ("minimax-h3.cover.webp", "minimax-h3.icon.webp")
        }
        "pinokio" => ("pinokio.cover.webp", "pinokio.icon.webp"),
        "qwen3-tts" | "qwen3-tts-customvoice-0-6b" => ("qwen3-tts.cover.webp", "qwen3-tts.icon.webp"),
        "remotion" => ("remotion.cover.webp", "remotion.icon.webp"),
        "rea" => ("rea.cover.webp", "rea.icon.webp"),
        "inkling-2-mini-iq4-nl-gguf" | "mmproj-inkling-2-mini-q8-0-gguf" => {
            ("inkling-2-mini.cover.webp", "inkling-2-mini.icon.webp")
        }
        "lfm2-5-24b-a2b-q4-k-m-gguf" => ("liquid-ai.cover.webp", "liquid-ai.icon.webp"),
        "qwen3-8-27b-dflash2-q4-k-m-gguf"
        | "qwen3-8-27b-gsq-rco-iq3-s-gguf"
        | "qwen3-8-27b-uncensored-nomtp-q4-k-m-gguf"
        | "qwen3-8-27b-davidau-turbo-mtp-q4-k-m-gguf"
        | "mmproj-qwen3-8-27b-davidau-turbo-f16-gguf"
        | "mmproj-qwen3-8-27b-q8-0-gguf" => ("qwen3-8.cover.webp", "qwen3-8.icon.webp"),
        "trellis-2-4b" | "pixal3d-trellis-2" => ("trellis-2.cover.webp", "trellis-2.icon.webp"),
        "taste-skill" => ("taste-skill.cover.webp", "taste-skill.icon.webp"),
        "unreal-mcp" => ("unreal-mcp.cover.webp", "unreal-mcp.icon.webp"),
        "browser-use" => ("browser-use.cover.webp", "browser-use.icon.webp"),
        "superpowers" => ("superpowers.cover.webp", "superpowers.icon.webp"),
        "security-audit-revisione-statica" => ("cloudflare.cover.webp", "cloudflare.icon.webp"),
        "qwen-image-2-1-pack" => ("qwen-image-2-1.cover.webp", "qwen-image-2-1.icon.webp"),
        _ => return None,
    })
}

struct Bitmap<'a> {
    width: i32,
    height: i32,
    pixels: &'a [u8],
}

struct Artwork {
    width: i32,
    height: i32,
    pixels: Vec<u8>,
}

type ArtworkCache = HashMap<(PathBuf, &'static str, Option<u32>), Option<Artwork>>;

thread_local! {
    static ARTWORK: RefCell<ArtworkCache> = RefCell::default();
}

fn draw_art(
    root: &Path,
    file: &'static str,
    matte: Option<u32>,
    draw: impl FnOnce(&Bitmap<'_>),
) -> bool {
    if file.is_empty() {
        return false;
    }
    ARTWORK.with(|cache| {
        let mut cache = cache.borrow_mut();
        let artwork =
            cache
                .entry((root.to_owned(), file, matte))
                .or_insert_with(|| {
                    // Prefer portable custom artwork; a fresh workspace
                    // must still render the exact same bundled assets.
                    let path = root.join("Artwork").join(file);
                    std::fs::read(path).ok().and_then(|bytes| decode_art(&bytes, matte).ok())
                        .or_else(|| {
                            crate::artwork::FILES.iter()
                                .find(|(name, _)| *name == file)
                                .and_then(|(_, bytes)| decode_art(bytes, matte).ok())
                        })
                });
        if let Some(artwork) = artwork {
            draw(&Bitmap {
                width: artwork.width,
                height: artwork.height,
                pixels: &artwork.pixels,
            });
            true
        } else {
            false
        }
    })
}

fn decode_art(bytes: &[u8], matte: Option<u32>) -> image::ImageResult<Artwork> {
    let image = image::load_from_memory(bytes)?;
    let limit = if matte.is_some() { 256 } else { 768 };
    let image = if image.width().max(image.height()) > limit {
        image.thumbnail(limit, limit)
    } else {
        image
    };
    let (width, height) = (image.width(), image.height());
    let mut pixels = image.into_rgba8().into_raw();
    for pixel in pixels.chunks_exact_mut(4) {
        pixel.swap(0, 2); // Win32 DIB: BGRA, top-down.
        if let Some(matte) = matte {
            let alpha = u32::from(pixel[3]);
            for (channel, shift) in pixel[..3].iter_mut().zip([0, 8, 16]) {
                let background = (matte >> shift) & 255;
                *channel = ((u32::from(*channel) * alpha + background * (255 - alpha)) / 255) as u8;
            }
            pixel[3] = 255;
        }
    }
    Ok(Artwork { width: width as i32, height: height as i32, pixels })
}

#[cfg(test)]
#[test]
fn embedded_account_icons_decode() {
    for bytes in ACCOUNT_ICONS {
        let image = decode_art(bytes, Some(PANEL)).unwrap();
        assert!(image.width > 0 && image.height > 0);
        assert!(image.width.max(image.height) <= 256);
        assert_eq!(image.pixels.len(), (image.width * image.height * 4) as usize);
    }
}

#[cfg(test)]
#[test]
fn embedded_catalog_art_decodes_without_workspace() {
    let missing = std::env::temp_dir().join(format!("peartolauncher-art-test-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    assert!(!missing.exists());
    for entry in peartolauncher::catalog() {
        if let Some((cover, icon)) = catalog_art_files(&entry.id) {
            for (name, matte) in [(cover, None), (icon, Some(SIDE))] {
                assert!(draw_art(&missing, name, matte, |bitmap| {
                    assert!(bitmap.width > 0 && bitmap.height > 0);
                    assert_eq!(bitmap.pixels.len(), (bitmap.width * bitmap.height * 4) as usize);
                }), "Missing or invalid embedded asset: {name}");
            }
        }
    }
}

#[cfg(test)]
#[test]
fn catalog_art_matches_supplied_variants() {
    assert_eq!(
        catalog_art_files("atomic-agent"),
        Some(("atomic-agent.cover.webp", "atomic-agent.icon.webp"))
    );
    assert_eq!(
        catalog_art_files("qwen3-8-27b-dflash2-q4-k-m-gguf"),
        Some(("qwen3-8.cover.webp", "qwen3-8.icon.webp"))
    );
    assert_eq!(catalog_art_files("security-audit-revisione-statica"), Some(("cloudflare.cover.webp", "cloudflare.icon.webp")));
    assert_eq!(catalog_art_files("nvidia-cuda-toolkit"), None);
}

impl Drop for Canvas {
    fn drop(&mut self) {
        unsafe {
            for font in self.fonts {
                DeleteObject(font);
            }
        }
    }
}

pub struct Surface {
    pub dc: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}
impl Surface {
    pub fn new(dc: HDC, w: i32, h: i32) -> Option<Self> {
        if w < 1 || h < 1 {
            return None;
        }
        unsafe {
            let buffer = CreateCompatibleDC(dc);
            if buffer.is_null() {
                return None;
            }
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            info.bmiHeader.biWidth = w;
            info.bmiHeader.biHeight = -h;
            info.bmiHeader.biPlanes = 1;
            info.bmiHeader.biBitCount = 32;
            info.bmiHeader.biCompression = BI_RGB;
            let mut pixels = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if bitmap.is_null() || pixels.is_null() {
                DeleteDC(buffer);
                return None;
            }
            let previous = SelectObject(buffer, bitmap);
            Some(Self {
                dc: buffer,
                bitmap,
                previous,
            })
        }
    }
}
impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.previous);
            DeleteObject(self.bitmap);
            DeleteDC(self.dc);
        }
    }
}
