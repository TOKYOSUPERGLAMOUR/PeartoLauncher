use super::*;

pub fn sidebar(w: i32) -> i32 {
    if w < 750 { 64 } else if w < 900 { 160 } else { 182 }
}
// Content is laid out in the same logical coordinates with or without tabs.
// With no running app, reclaim the former 59px breadcrumb strip.
pub(crate) fn content_shift(has_tabs: bool) -> i32 {
    if has_tabs { 0 } else { -59 }
}
fn shifted_rect(mut r: RECT, dy: i32) -> RECT {
    r.top += dy;
    r.bottom += dy;
    r
}
pub(crate) fn visible_modal_bounds(left: i32, right: i32, h: i32, has_tabs: bool) -> RECT {
    let dy = content_shift(has_tabs);
    let (x,y,w,mh) = catalog_view::modal_bounds(left,right,h-dy);
    shifted_rect(rect(x,y,w,mh),dy)
}
// Browser-style tabs: one shared surface, separate title and close hit targets.
const APP_TAB_WIDTH: i32 = 152;
const APP_TAB_GAP: i32 = 4;
fn app_tab_bounds(x: i32, width: i32) -> (RECT, RECT, RECT) {
    let tab = rect(x, 13, width, 32);
    let close = rect(tab.right - 27, tab.top + 4, 23, 24);
    let title = rect(tab.left + 10, tab.top, width - 40, 32);
    (tab, title, close)
}
// Activity service cards share the download queue scroll viewport.
const SERVICE_CARD_HEIGHT: i32 = 136;
const SERVICE_CARD_GAP: i32 = 16;

struct InstallationCard {
    title: String,
    status: String,
    log: Option<Action>,
    cancel: Option<Action>,
}

impl InstallationCard {
    fn background(title: &str, status: &str, log: Option<&str>) -> Self {
        Self {
            title: title.into(),
            status: status.into(),
            log: log.map(|name| Action::LogFile(Some(name.into()))),
            cancel: None,
        }
    }
}

fn service_grid(width: i32, height: i32) -> (usize, i32, usize) {
    let columns = if width >= 760 { 2 } else { 1 };
    let card_width = (width - (columns - 1) * SERVICE_CARD_GAP).max(1) / columns;
    let rows = ((height + SERVICE_CARD_GAP) / (SERVICE_CARD_HEIGHT + SERVICE_CARD_GAP)).max(1);
    (columns as usize, card_width, rows as usize)
}

fn activity_layout(jobs: usize, services: usize, columns: usize, warnings: usize) -> (usize,usize,usize) {
    let queue = if jobs == 0 { 76 } else { jobs*69-10 };
    let rows = services.div_ceil(columns.max(1));
    let cards = if rows == 0 { 76 } else { rows*SERVICE_CARD_HEIGHT as usize+(rows-1)*SERVICE_CARD_GAP as usize };
    let warning = if warnings == 0 { 0 } else { 16+44+warnings*20 };
    (queue,cards,queue+16+65+cards+warning)
}

// Account is the only settings surface; Downloads is a direct sidebar action.
const SETTINGS_TOP: i32 = 150;
const SETTINGS_ACCOUNT_HEIGHT: i32 = 122;
const SETTINGS_MODEL_HEIGHT: i32 = 66;
const SETTINGS_RECOVERY_HEIGHT: i32 = 48;
const CLOUD_AGENT_CARD_HEIGHT: i32 = 112;
const ACCOUNT_ICON_SIZE: i32 = 80;
const ACCOUNT_ICON_GUTTER: i32 = 16;
fn settings_account_height(connected: bool) -> i32 {
    SETTINGS_ACCOUNT_HEIGHT + if connected { SETTINGS_MODEL_HEIGHT } else { 0 }
}
fn settings_account_top(_recovery: bool) -> i32 { SETTINGS_TOP }
fn settings_end(recovery: bool, connected: bool) -> i32 {
    settings_account_top(recovery) + settings_account_height(connected)
        + CLOUD_AGENT_CARD_HEIGHT * (cloud_agents::AGENTS.len() as i32 + 1)
        + if recovery { SETTINGS_RECOVERY_HEIGHT } else { 0 }
}
fn settings_max_scroll(h: i32, recovery: bool, connected: bool) -> i32 {
    (settings_end(recovery, connected) - (h - 44)).max(0)
}
fn settings_account_action(pending: bool, connected: bool) -> (&'static str, Action, u8) {
    if pending {
        ("Cancel", Action::ChatGptLogin, 1)
    } else if connected {
        ("Disconnect", Action::ChatGptLogout, 0)
    } else {
        ("Connect", Action::ChatGptLogin, 1)
    }
}


struct CardStatus {
    label: String,
    percent: Option<u8>,
    retry: Option<usize>,
}
impl CardStatus {
    fn from_job(index: usize, job: &Job) -> Self {
        if job.finished {
            return Self { label: if job.request.cancel.load(Ordering::Relaxed) { "Canceled" } else { "Error" }.into(), percent: None, retry: Some(index) };
        }
        let phase = if job.request.cancel.load(Ordering::Relaxed) { "Annullamento…" } else { &job.phase };
        let percent = if phase == "Download" { job.total.and_then(|t| catalog_status::percent(job.received,t)) } else { None };
        Self { label: catalog_status::phase_label(phase,percent), percent, retry: None }
    }
}

fn box_field(c: &Canvas, r: RECT) {
    c.shape(r, 8, PANEL, LINE);
}

fn account_header(c: &Canvas, x: i32, y: i32, width: i32, icon: AccountIcon, title: &str, status: &str) {
    let icon_x = x - ACCOUNT_ICON_SIZE - ACCOUNT_ICON_GUTTER;
    c.account_icon(rect(icon_x, y + 11, ACCOUNT_ICON_SIZE, ACCOUNT_ICON_SIZE), icon);
    c.label(title, x, y + 7, width, 30, 4, WHITE);
    c.label(status, x, y + 37, width, 22, 1, MUTED);
}

impl App {
    fn remaining_download_weight(&self, action: &Action) -> Option<String> {
        let mut bytes = 0u64;
        let mut unknown = false;
        let mut add = |index: usize, file_index: usize| {
            let entry = &self.entries[index];
            let file = &entry.files[file_index];
            if storage::destination(&self.root, entry, file).is_some_and(|path| {
                !path.is_file() && !self.jobs.iter().any(|job| !job.finished && job.request.path == path)
            }) {
                bytes = bytes.saturating_add(file.bytes);
                unknown |= file.bytes == 0;
            }
        };
        match *action {
            Action::Queue(index, Some(file)) => add(index, file),
            Action::Queue(index, None) => {
                for file in 0..self.entries[index].files.len() { add(index, file); }
            }
            Action::QueuePack(pack) => {
                for (index, file) in catalog_view::pack_files(&self.entries, pack) { add(index, file); }
            }
            _ => return None,
        }
        (bytes != 0).then(|| rounded_disk_size(bytes, unknown))
    }

    fn button(&mut self, c: &Canvas, r: RECT, label: &str, action: Action, kind: u8) {
        let weight = self.remaining_download_weight(&action);
        self.weighted_button(c, r, label, weight.as_deref(), action, kind);
    }

    fn weighted_button(&mut self, c: &Canvas, r: RECT, label: &str, weight: Option<&str>, action: Action, kind: u8) {
        if let Some(weight) = weight {
            let full = format!("{label} {weight}");
            let room = r.right - r.left - 10;
            if c.text_width(&full, 2) <= room {
                self.button_with_label(c, r, &full, action, kind, 2);
            } else if c.text_width(&full, 0) <= room {
                self.button_with_label(c, r, &full, action, kind, 0);
            } else {
                self.button_with_label(c, r, weight, action, kind, 2);
            }
        } else {
            self.button_with_label(c, r, label, action, kind, 2);
        }
    }

    fn button_with_label(&mut self, c: &Canvas, r: RECT, label: &str, action: Action, kind: u8, font: usize) {
        let hover = contains(r, self.hover.0, self.hover.1);
        let focused = self.focus == Some(self.hits.len());
        let (fill, border, ink) = match kind {
            1 => (
                if hover { 0xf0f0f0 } else { 0xe5e5e5 },
                if focused { ACCENT } else { 0xf5f5f5 },
                BG,
            ),
            2 => (
                if hover { 0x282828 } else { 0x202020 },
                if focused { ACCENT } else { 0x525252 },
                ACCENT,
            ),
            3 => (
                if hover { 0x202020 } else { PANEL },
                if focused {
                    ACCENT
                } else {
                    if hover { LINE } else { PANEL }
                },
                MUTED,
            ),
            _ => (
                if hover { 0x222222 } else { 0x1b1b1b },
                if focused { ACCENT } else { LINE },
                WHITE,
            ),
        };
        c.shape(r, 8, fill, border);
        c.center(label, r, font, ink);
        self.hits.push(Hit { bounds: r, action });
    }

    fn app_tab(&mut self, c: &Canvas, x: i32, width: i32, i: usize) {
        let (tab, title, close) = app_tab_bounds(x, width);
        let selected = self.selected == Some(i);
        let hovered = contains(tab, self.hover.0, self.hover.1);
        let focus_title = self.focus == Some(self.hits.len());
        let focus_close = self.focus == Some(self.hits.len() + 1);
        let hover_close = contains(close, self.hover.0, self.hover.1);
        let fill = if selected || hovered { 0x252525 } else { 0x191919 };
        let border = if focus_title { ACCENT } else if selected { 0x525252 } else { LINE };
        c.shape(tab, 8, fill, border);
        c.label(&self.tabs[i].title, title.left, title.top, title.right - title.left,
            title.bottom - title.top, 2, if selected || hovered { WHITE } else { MUTED });
        // Draw the close icon inside the shared surface, not as a separate button.
        if hover_close || focus_close {
            c.shape(close, 6, 0x3a3a3a, if focus_close { ACCENT } else { 0x3a3a3a });
        }
        c.center("×", close, 3, if hover_close || focus_close { WHITE } else { MUTED });
        // Disjoint hit regions preserve mouse and keyboard access to both actions.
        self.hits.push(Hit { bounds: rect(tab.left, tab.top, close.left - tab.left, 32), action: Action::Tab(i) });
        self.hits.push(Hit { bounds: close, action: Action::CloseTab(i) });
    }

    pub fn render(&mut self, c: &Canvas, w: i32, h: i32) {
        self.hits.clear();
        self.detail_bounds = None;
        self.catalog_bar = None;
        self.list_bars.clear();
        self.log_frame = None;
        c.fill(rect(0, 0, w, h), BG);
        let side = self.sidebar_width(w);
        let left = side + 30;
        let right = w - 30;
        if side > 0 {
            c.fill(rect(0, 0, side, h), SIDE);
            c.fill(rect(side - 1, 0, 1, h), LINE);
            let compact = side <= 100;
            if !compact {
                let title = rect(10, 10, side - 20, 34);
                let highlighted = contains(title, self.hover.0, self.hover.1)
                    || self.focus == Some(self.hits.len());
                c.label("PeartoLauncher", 20, 15, side-40, 24, 1, if highlighted { WHITE } else { MUTED });
                self.hits.push(Hit { bounds: title, action: Action::OpenLauncherArtwork });
            }
            // Keep navigation and the transfer indicator visually distinct.
            let downloading = self.has_active_download();
            let installing = !downloading && self.has_active_installation();
            for (i, label) in PAGES.iter().copied().chain(std::iter::once("Downloads")).enumerate() {
                let bounds = rect(10, (if compact { 12 } else { 51 }) + i as i32 * 43, side - 20, 38);
                let active = i < PAGES.len() && self.page == i && self.selected.is_none();
                let hover = contains(bounds, self.hover.0, self.hover.1);
                let focus = self.focus == Some(self.hits.len());
                let fill = if active { 0x292929 } else if hover || focus { 0x1d1d1d } else { SIDE };
                if active || hover || focus {
                    c.shape(bounds, 7, fill, if focus { ACCENT } else { fill });
                }
                let tint = if active || hover { WHITE } else { MUTED };
                let icon_x = if compact { side / 2 } else { bounds.left + 20 };
                let icon_y = bounds.top + 19;
                c.nav_icon(i, icon_x, icon_y, 20, tint, fill);
                let show_indicator = i == 1 && (downloading || installing);
                if !compact {
                    let label_x = bounds.left + 39;
                    let label_w = bounds.right - label_x - if show_indicator { 31 } else { 10 };
                    c.label(label, label_x, bounds.top, label_w, 38, 2, tint);
                }
                if i == 1 && downloading {
                    if compact {
                        c.shape(rect(bounds.right-10,bounds.top+4,6,6),3,WHITE,WHITE);
                    } else {
                        let indicator = rect(bounds.right-28,bounds.top+8,22,22);
                        c.shape(indicator,6,0x383838,0x383838);
                        c.nav_icon(4, indicator.left+11, icon_y, 16, WHITE, 0x383838);
                    }
                } else if i == 1 && installing {
                    let frame = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |elapsed| (elapsed.as_millis() / 180) as usize);
                    if compact {
                        c.spinner(bounds.right-11,icon_y,14,frame,WHITE,SIDE);
                    } else {
                        let indicator = rect(bounds.right-28,bounds.top+8,22,22);
                        c.shape(indicator,6,0x383838,0x383838);
                        c.spinner(indicator.left+11,icon_y,16,frame,WHITE,0x383838);
                    }
                }
                self.hits.push(Hit { bounds, action: if i == PAGES.len() { Action::OpenFolder(self.root.join("Downloads")) } else { Action::Page(i) } });
            }
            self.hardware_footer(c, side, h);
        }
        if self.has_top_bar() {
            c.fill(rect(side, 0, w - side, 59), BG);
            c.fill(rect(side, 58, w - side, 1), LINE);
            let mut tab_x = left;
            self.button(
                c,
                rect(tab_x, 13, 36, 32),
                "☰",
                Action::ToggleSidebar,
                if self.sidebar_hidden { 2 } else { 0 },
            );
            tab_x += 46;
            let available = right - tab_x;
            let tab_width = APP_TAB_WIDTH.min(available);
            if tab_width >= 64 {
                let pitch = tab_width + APP_TAB_GAP;
                let slots = ((available + APP_TAB_GAP) / pitch).max(1) as usize;
                let start = self.selected.unwrap_or_default().saturating_sub(slots - 1);
                for i in start..self.tabs.len().min(start + slots) {
                    self.app_tab(c, tab_x, tab_width, i);
                    tab_x += pitch;
                }
            }
        }
        let dy = content_shift(self.has_top_bar());
        let h = h - dy;
        let mut hit_start = self.hits.len();
        let hover = self.hover;
        // Save/restore the GDI viewport and map every interactive rectangle
        // back into client coordinates after painting.
        let saved = c.clip(rect(0,0,w,h));
        c.shift_y(dy);
        self.hover = (hover.0,hover.1-dy);
        if let Some(i) = self.selected {
            if self.tabs[i].embedded_terminal {
                self.tab_screen(c, side, w, h, i);
            } else {
                self.tab_screen(c, left, right, h, i);
            }
        } else if self.catalog_drawer_open() {
            self.catalog_screen(c, left, right, h);
            // Modal: no hit-testing or keyboard navigation into the background.
            self.hits.clear();
            hit_start = 0;
            self.catalog_bar = None;
            self.catalog_modal(c, left, right, h);
        } else {
            match &self.view {
                Some(View::Detail(i)) => { self.details(c, left, right, h, *i, false); },
                Some(View::Edit(i, _)) => self.profile_screen(c, left, right, h, *i),
                Some(View::Restore(path, config)) => {
                    let desc = format!(
                        "{} · {} profiles · Model: {}",
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        config.profiles.len(),
                        config.model
                    );
                    c.label("Backup preview", left, 88, right - left, 50, 5, WHITE);
                    c.label(&desc, left, 151, right - left, 34, 1, MUTED);
                    c.label(
                        "Restoring replaces the workspace settings and profiles.",
                        left,
                        193,
                        right - left,
                        28,
                        1,
                        MUTED,
                    );
                    self.button(
                        c,
                        rect(left, 242, 114, 34),
                        "Restore",
                        Action::ApplyRestore,
                        1,
                    );
                    self.button(
                        c,
                        rect(left + 126, 242, 105, 34),
                        "Cancel",
                        Action::Home,
                        0,
                    );
                }
                Some(View::CatalogPack(p)) => { self.catalog_pack_screen(c, left, right, *p); },
                Some(View::ComfyLaunch(i, workflow)) => { self.comfy_launch_screen(c, left, right, *i, *workflow); },
                None => match self.page {
                    0 => self.catalog_screen(c, left, right, h),
                    1 => self.downloads(c, left, right, h),
                    2 => self.logs(c, left, right, h),
                    3 => self.settings(c, left, right, h),
                    _ => self.catalog_screen(c, left, right, h),
                },
            }
        }
        if !self.message.is_empty() {
            let r = rect(left, h - 36, right - left, 26);
            c.shape(r, 7, 0x292929, 0x444444);
            c.label(
                &self.message,
                left + 10,
                h - 36,
                right - left - 20,
                26,
                0,
                WHITE,
            );
        }
        self.hover = hover;
        c.restore(saved);
        for hit in &mut self.hits[hit_start..] {
            hit.bounds = shifted_rect(hit.bounds,dy);
        }
        self.catalog_bar = self.catalog_bar.map(|(track,thumb)| (shifted_rect(track,dy),shifted_rect(thumb,dy)));
        if let Some(frame) = &mut self.log_frame {frame.shift(dy);}
        for bar in &mut self.list_bars {
            bar.track = shifted_rect(bar.track,dy);
            bar.thumb = shifted_rect(bar.thumb,dy);
        }
    }

    fn hardware_footer(&self, c: &Canvas, side: i32, h: i32) {
        let narrow = side <= 100;
        let x = if narrow { 5 } else { 16 };
        let width = side - 2*x;
        let row = if narrow { 64 } else { 46 };
        let group_gap = 18;
        let inset = if narrow { 3 } else { 9 };
        let bar_width = width - inset * 2;
        let content_x = x + inset;
        let mut y = h - 12 - 4 * row - group_gap;
        self.driver_footer(c, side, y - 108);
        let memory = monitor::memory();
        let metrics = self.gpu.as_ref().and_then(|g| g.metrics.as_ref());
        let percent = |v: Option<f32>| v.map(|n| format!("{:.0}%", n*100.0)).unwrap_or_else(|| "N/A".into());
        let mem_text = |m: Option<(u64,u64)>| m.map(|(u,t)| {
            let gib = 1073741824.0;
            if narrow { format!("{:.1} /\n{:.1} GiB", u as f64/gib, t as f64/gib) }
            else { format!("{:.1} / {:.1} GiB", u as f64/gib, t as f64/gib) }
        }).unwrap_or_else(|| "N/A".into());
        let load = metrics.and_then(|m| m.load);
        let vram = metrics.and_then(|m| m.memory);
        for (i, (label, value, fraction)) in [
            ("CPU", percent(self.cpu_load), self.cpu_load),
            ("RAM", mem_text(memory), memory.map(|(u,t)| u as f32/t.max(1) as f32)),
            ("GPU", percent(load), load),
            ("VRAM", mem_text(vram), metrics.and_then(|m| m.memory_fraction())),
        ].into_iter().enumerate() {
            if i == 2 {
                y += group_gap;
            }
            c.shape(rect(x, y, width, row - 4), 7, PANEL, LINE);
            if narrow {
                c.label(label, content_x, y + 2, bar_width, 16, 0, FAINT);
                for (j, line) in value.lines().enumerate() {
                    c.label(line, content_x, y + 18 + j as i32 * 15, bar_width, 15, 0, WHITE);
                }
            } else {
                c.label(&format!("{label} {value}"), content_x, y + 3, bar_width, 22, 0, WHITE);
            }
            let bar_y = y + row - 13;
            c.fill(rect(content_x, bar_y, bar_width, 4), 0x414141);
            if let Some(v) = fraction.filter(|v| v.is_finite()) {
                let filled = (bar_width as f32 * v.clamp(0.0, 1.0)) as i32;
                if filled > 0 { c.fill(rect(content_x, bar_y, filled, 4), ACCENT); }
            }
            y += row;
        }
    }

    fn driver_footer(&self, c: &Canvas, side: i32, y: i32) {
        let x = if side > 100 { 16 } else { 5 };
        let width = side - 2*x;
        let (driver,cuda) = match self.gpu.as_ref() {
            Some(gpu) => gpu.driver_cuda_values(),
            None => ("…".into(),"…".into()),
        };
        let driver_label = if side > 100 { "NVIDIA driver" } else { "Driver" };
        c.label(driver_label,x,y+8,width,19,0,FAINT);
        c.label(&driver,x,y+27,width,20,2,WHITE);
        if side > 100 {
            c.label("CUDA driver",x,y+50,width,19,0,FAINT);
            c.label(&cuda,x,y+69,width,20,2,WHITE);
        } else {
            // Keep the full wording legible in the icon-only sidebar.
            c.label("Driver",x,y+48,width,14,0,FAINT);
            c.label("CUDA",x,y+62,width,14,0,FAINT);
            c.label(&cuda,x,y+77,width,20,2,WHITE);
        }
    }


    fn page_title(&self, c: &Canvas, left: i32, right: i32, title: &str) {
        c.label(title, left, 81, right - left, 55, 5, WHITE);
    }

    fn header(&self, c: &Canvas, left: i32, right: i32, title: &str, desc: &str) {
        self.page_title(c, left, right, title);
        c.label(desc, left, 139, right - left, 27, 6, MUTED);
    }

    // Installation state is independent of the current button label: running
    // apps, disabled skills and apps awaiting a dependency update still count.
    pub(super) fn catalog_item_installed(&self, item: catalog_view::Item) -> bool {
        match item {
            catalog_view::Item::Pack(pack) => catalog_view::llm_variants(pack).iter().any(|v| {
                v.required().all(|id| self.llm_file_ready(id))
            }),
            catalog_view::Item::Entry(index) => {
                let e = &self.entries[index];
                match e.id.as_str() {
                    "blender-mcp" => return self.config.external_mcp.contains_key("blender"),
                    "unreal-mcp" => return self.config.external_mcp.contains_key("unreal-mcp"),
                    "artcraft-suite" => return self.config.external_mcp.iter().any(|(name, spec)| {
                        external_mcp::is_artcraft(name, spec)
                    }),
                    _ => {}
                }
                if let Some(skill) = skills::find(&e.id) {
                    return skills::SKILL_TARGETS.into_iter().any(|agent| {
                        matches!(skills::status(&self.root, agent, skill), skills::Status::Enabled | skills::Status::Disabled | skills::Status::Partial)
                    }) || (e.id == "browser-use" && installer::browser_cli(&self.root).is_some());
                }
                if self.config.profiles.get(&e.id).is_some_and(|p| {
                    (!p.program.is_empty() && workspace::resolve(&self.root, &p.program).is_file()) || (p.program.is_empty() && web_url(&p.endpoint).is_some())
                }) { return true; }
                if installer::supported(&e.id) { return false; }
                !e.files.is_empty() && e.files.iter().all(|file| {
                    storage::destination(&self.root, e, file).is_some_and(|path| {
                        path.is_file() && !self.jobs.iter().any(|j| !j.finished && j.request.path == path)
                    })
                })
            }
        }
    }

    fn catalog_screen(&mut self, c: &Canvas, left: i32, right: i32, h: i32) {
        let w = right - left;
        let toolbar = catalog_view::toolbar_layout(w, catalog_view::FILTER_LABELS);
        let (sx, sy, search_w) = toolbar.search;
        let sx = left + sx;
        let sh = catalog_view::SEARCH_HEIGHT;
        box_field(c, rect(sx, sy, search_w, sh));
        c.label("⌕", sx + 12, sy, 24, sh, 4, FAINT);
        if self.query.is_empty() {
            c.label("Search the catalog…", sx + 38, sy, search_w - 48, sh, 1, FAINT);
        } else if self.catalog_drawer_open() {
            c.label(&self.query, sx + 38, sy, search_w - 48, sh, 1, WHITE);
        }
        self.hits.push(Hit {
            bounds: rect(sx, sy, search_w, sh),
            action: Action::Search,
        });
        for (i, &(x, y, bw)) in toolbar.filters.iter().enumerate() {
            self.button(c, rect(left + x, y, bw, 31), catalog_view::FILTER_LABELS[i], Action::Filter(i),
                if self.filter == i { 2 } else { 0 });
        }
        let grid = toolbar.bottom + 12;
        let bottom = h - 44;
        let viewport = (bottom - grid).max(1);
        let gap = catalog_view::CARD_GAP;
        let (columns, cw, card_h) = catalog_view::grid_layout_zoom(w - 15, self.config.catalog_zoom);
        let group = FILTERS[self.filter];
        let mut items = catalog_view::items(&self.entries, group, &self.query, storage::WORKFLOWS);
        if group == catalog_view::INSTALLED_FILTER {
            items.retain(|&item| self.catalog_item_installed(item));
        }
        let count = items.len();
        self.catalog_height = viewport;
        self.catalog_max = catalog_view::scroll_max(count, columns as usize, card_h, gap, viewport);
        self.offset = self.offset.clamp(0, self.catalog_max);
        if count == 0 {
            box_field(c, rect(left, grid, w, 110));
            let empty = if group == catalog_view::INSTALLED_FILTER && self.query.trim().is_empty() {
                "No resources installed."
            } else { "No resources found." };
            c.center(empty, rect(left, grid, w, 110), 3, MUTED);
        }
        let viewport_rect = rect(left, grid, w - 15, viewport);
        let saved = c.clip(viewport_rect);
        let hit_start = self.hits.len();
        for (pos,item) in items.iter().enumerate() {
            let x = left + (pos as i32 % columns) * (cw + gap);
            let yy = grid + (pos as i32 / columns) * (card_h + gap) - self.offset;
            if yy + card_h <= grid || yy >= bottom { continue; }
            let r = rect(x, yy, cw, card_h);
            match *item {
                catalog_view::Item::Entry(index) => {
                    let e = self.entries[index].clone();
                    let category = match e.group.as_str() {
                        "Modelli" => "MODELS", "ComfyUI" => "COMFYUI", "Pinokio" => "PINOKIO",
                        "Skill" => "SKILL", _ => "APP",
                    };
                    let (label, primary) = self.catalog_action(index);
                    let status = self.entry_card_status(index);
                    let detail = if e.id == catalog_view::COMFY_RUNTIME && self.config.profiles.contains_key(&e.id) {
                        Some(Action::Launch(index))
                    } else { self.resource_has_details(index).then_some(Action::Select(index)) };
                    self.card(c,r,index,Some(&e.id),category,catalog_view::card_title(&e),&e.desc,
                        detail,Some(("Source", Action::Source(index))), label, primary, status, *item);
                }
                catalog_view::Item::Pack(p) => {
                    let pack = &catalog_view::PACKS[p];
                    let members = catalog_view::members(&self.entries,p);
                    if let Some(&index) = members.first() {
                        let id = self.entries[index].id.clone();
                        let files = catalog_view::pack_files(&self.entries,p);
                        let missing: Vec<_> = files.iter().filter_map(|&(i,f)| {
                            storage::destination(&self.root,&self.entries[i],&self.entries[i].files[f])
                                .filter(|path| !path.is_file())
                        }).collect();
                        let base_ready = catalog_view::llm_variants(p).iter().any(|v| self.llm_file_ready(v.model));
                        let (label,primary) = if base_ready || missing.is_empty() {
                            ("Open",Some(Action::CatalogPack(p)))
                        } else if missing.iter().all(|path| self.jobs.iter().any(|job| !job.finished && &job.request.path == path)) {
                            ("Queued…",None)
                        } else { ("Install",Some(Action::QueuePack(p))) };
                        let status = self.file_card_status(&files);
                        self.card(c,r,index,Some(&id),"MODELS",pack.name,pack.description,
                            Some(Action::CatalogPack(p)),Some(("Source",Action::PackSource(p))),label,primary,status, *item);
                    }
                }

            }
        }
        c.restore(saved);
        // Prevent clipped cards from intercepting search, filters or the footer.
        let mut clipped = self.hits.split_off(hit_start);
        for hit in &mut clipped {
            hit.bounds.left = hit.bounds.left.max(viewport_rect.left);
            hit.bounds.right = hit.bounds.right.min(viewport_rect.right);
            hit.bounds.top = hit.bounds.top.max(viewport_rect.top);
            hit.bounds.bottom = hit.bounds.bottom.min(viewport_rect.bottom);
        }
        self.hits.extend(clipped.into_iter().filter(|hit| hit.bounds.left < hit.bounds.right && hit.bounds.top < hit.bounds.bottom));
        if self.catalog_max > 0 {
            let track = rect(right - 9, grid, 7, viewport);
            c.shape(track, 4, 0x222222, 0x222222);
            let thumb_h = ((viewport as i64 * viewport as i64) / (viewport as i64 + self.catalog_max as i64)) as i32;
            let thumb_h = thumb_h.max(24).min(viewport);
            let thumb_y = grid + ((viewport - thumb_h) as i64 * self.offset as i64 / self.catalog_max as i64) as i32;
            c.shape(rect(right - 9, thumb_y, 7, thumb_h),4,0x777777,0x777777);
            self.catalog_bar = Some((rect(right-14,grid,14,viewport),rect(right-14,thumb_y,14,thumb_h)));
            if thumb_y > grid { self.hits.push(Hit{bounds:rect(right-14,grid,14,thumb_y-grid),action:Action::CatalogScroll(-viewport)}); }
            if thumb_y + thumb_h < bottom { self.hits.push(Hit{bounds:rect(right-14,thumb_y+thumb_h,14,bottom-thumb_y-thumb_h),action:Action::CatalogScroll(viewport)}); }
        }
        c.label(&format!("{count} resources"),left,h-38,(w-178).max(0),27,0,FAINT);
        let zoom=catalog_view::normalized_zoom(self.config.catalog_zoom);
        self.button(c,rect(right-150,h-36,150,25),&format!("Zoom {zoom}% · Reset"),Action::CatalogZoom((100-zoom)/10),0);
    }

    // The same body renderer measures and paints the controls. The measurement
    // pass is clipped out and its temporary hit targets are discarded.
    fn detail_body(&mut self,c:&Canvas,l:i32,r:i32,h:i32)->i32 {
        match self.view {
            Some(View::Detail(i)) => self.details(c,l,r,h,i,true),
            Some(View::CatalogPack(p)) => self.catalog_pack_screen(c,l,r,p),
            Some(View::ComfyLaunch(i,workflow)) => self.comfy_launch_screen(c,l,r,i,workflow),
            _ => 76,
        }
    }

    fn catalog_modal(&mut self, c: &Canvas, left: i32, right: i32, h: i32) {
        let (x,_,width,_) = catalog_view::modal_bounds(left,right,h);
        let l=x+22;
        let r=x+width-28;
        let start=self.hits.len();
        let hover=self.hover;
        let saved=c.clip(rect(0,0,0,0));
        self.hover=(-1,-1);
        let end=self.detail_body(c,l,r,h);
        self.hover=hover;
        c.restore(saved);
        self.hits.truncate(start);
        let (x,top,width,height)=catalog_view::fitted_modal_bounds(left,right,h,end);
        let modal_right=x+width;
        let body_top=top+52;
        let body_height=(height-70).max(1);
        let content=rect(l,body_top,r-l,body_height);
        self.detail_bounds=Some(shifted_rect(rect(x,top,width,height),content_shift(self.has_top_bar())));
        self.detail_height=body_height;
        self.detail_max=catalog_view::detail_scroll_max(end,body_height);
        self.detail_scroll=self.detail_scroll.clamp(0,self.detail_max);
        c.dim(rect(0,0,right+30,h));
        c.shape(rect(x-3,top-2,width+6,height+7),12,0x0b0b0b,0x0b0b0b);
        c.shape(rect(x,top,width,height),12,PANEL,LINE);
        c.label("Details",l,top+10,width-84,30,3,WHITE);
        self.button(c,rect(modal_right-44,top+10,30,30),"×",Action::Page(0),3);
        let start=self.hits.len();
        let shift=body_top-76-self.detail_scroll;
        let saved=c.clip(content);
        c.shift_y(shift);
        self.hover=if contains(content,hover.0,hover.1) {(hover.0,hover.1-shift)} else {(-1,-1)};
        self.detail_body(c,l,r,h);
        self.hover=hover;
        c.restore(saved);
        let mut hits=self.hits.split_off(start);
        for hit in &mut hits {
            hit.bounds.left=hit.bounds.left.max(content.left);
            hit.bounds.right=hit.bounds.right.min(content.right);
            hit.bounds.top=(hit.bounds.top+shift).max(content.top);
            hit.bounds.bottom=(hit.bounds.bottom+shift).min(content.bottom);
        }
        self.hits.extend(hits.into_iter().filter(|hit|hit.bounds.left<hit.bounds.right && hit.bounds.top<hit.bounds.bottom));
        if self.detail_max>0 {
            let track=rect(modal_right-13,body_top,5,body_height);
            c.shape(track,4,0x242424,0x242424);
            let thumb_h=((body_height as i64*body_height as i64)/(body_height as i64+self.detail_max as i64)) as i32;
            let thumb_h=thumb_h.max(24).min(body_height);
            let thumb_y=body_top+((body_height-thumb_h) as i64*self.detail_scroll as i64/self.detail_max as i64) as i32;
            c.shape(rect(modal_right-13,thumb_y,5,thumb_h),4,0x777777,0x777777);
            self.catalog_bar=Some((rect(modal_right-18,body_top,14,body_height),rect(modal_right-18,thumb_y,14,thumb_h)));
            if thumb_y>body_top { self.hits.push(Hit{bounds:rect(modal_right-18,body_top,14,thumb_y-body_top),action:Action::DetailScroll(-body_height)}); }
            if thumb_y+thumb_h<content.bottom { self.hits.push(Hit{bounds:rect(modal_right-18,thumb_y+thumb_h,14,content.bottom-thumb_y-thumb_h),action:Action::DetailScroll(body_height)}); }
        }
    }

    // Prefer a currently running retry over obsolete failed attempts.
    fn latest_card_job(&self, matches: impl Fn(&Job) -> bool) -> Option<(usize, &Job)> {
        self.jobs.iter().enumerate().rev().find(|(_,j)| !j.finished && matches(j))
            .or_else(|| self.jobs.iter().enumerate().rev().find(|(_,j)| matches(j)))
    }

    fn file_card_status(&self, files: &[(usize, usize)]) -> Option<CardStatus> {
        let mut parts = Vec::new();
        let mut download = false;
        let mut verify = false;
        let mut connecting = false;
        let mut queued = false;
        let mut cancelling = false;
        let mut failure = None;
        let mut seen = std::collections::HashSet::new();
        for &(index, file_index) in files {
            let e = &self.entries[index];
            let file = &e.files[file_index];
            let Some(path) = storage::destination(&self.root,e,file) else { continue; };
            if !seen.insert(path.clone()) { continue; }
            let job = self.latest_card_job(|j| j.install.is_none() && j.request.path == path);
            let mut total = file.bytes;
            let mut received = 0;
            if let Some((i,j)) = job {
                if !j.finished {
                    total = j.total.filter(|&t| t > 0).unwrap_or(total);
                    received = j.received;
                    if j.request.cancel.load(Ordering::Relaxed) { cancelling = true; }
                    else { match j.phase.as_str() {
                        "Download" => download = true,
                        "Verifica" => verify = true,
                        "In coda" => queued = true,
                        _ => connecting = true,
                    }}
                } else if !path.is_file() && j.failed { failure = Some((i,j)); }
            }
            if path.is_file() && !job.is_some_and(|(_,j)| !j.finished) {
                let actual = path.metadata().map(|m| m.len()).unwrap_or(0);
                if actual > 0 { total = actual; }
                received = total;
            }
            parts.push((received,total));
        }
        let phase = if cancelling { "Annullamento…" } else if download { "Download" }
            else if verify { "Verifica" } else if connecting { "Connessione" }
            else if queued { "In coda" } else {
                return failure.map(|(i,j)| CardStatus::from_job(i,j));
            };
        let percent = if phase == "Download" { catalog_status::weighted_percent(parts) } else { None };
        Some(CardStatus { label: catalog_status::phase_label(phase,percent), percent, retry: None })
    }

    fn entry_card_status(&self, index: usize) -> Option<CardStatus> {
        let e = &self.entries[index];
        let own = self.latest_card_job(|j| j.install == Some(index));
        if let Some((i,j)) = own {
            if !j.finished { return Some(CardStatus::from_job(i,j)); }
        }
        let files: Vec<_> = (0..e.files.len()).map(|f| (index,f)).collect();
        let direct = self.file_card_status(&files);
        if direct.as_ref().is_some_and(|s| s.retry.is_none()) { return direct; }
        // Optional hidden model packs are displayed on their parent card only
        // when their own transfer has actually been requested.
        for id in catalog_view::related(&e.id) {
            if let Some(i) = self.entries.iter().position(|entry| entry.id == *id) {
                let related: Vec<_> = (0..self.entries[i].files.len()).map(|f| (i,f)).collect();
                if let Some(status) = self.file_card_status(&related) { return Some(status); }
            }
        }
        if let Some((i,j)) = own {
            // An unsuccessful update must not hide the switch of a still-installed skill.
            let installed_skill = skills::find(&e.id).is_some_and(|skill| matches!(skills::shared_status(&self.root,skill),
                skills::Status::Enabled | skills::Status::Disabled));
            if j.failed && !installed_skill { return Some(CardStatus::from_job(i,j)); }
        }
        if direct.is_some() { return direct; }
        // Companion installation is relevant after requesting this resource,
        // not on every unrelated card while ComfyUI or Pinokio installs.
        if let Some(runtime) = catalog_view::required_runtime(e) {
            let requested = own.is_some() || self.config.profiles.contains_key(&e.id)
                || (!e.files.is_empty() && e.files.iter().all(|f| storage::destination(&self.root,e,f).is_some_and(|p| p.is_file())));
            if requested && !self.runtime_ready(runtime) {
                if let Some((i,j)) = self.latest_card_job(|j| j.install.is_some_and(|k| self.entries[k].id == runtime)) {
                    if !j.finished || j.failed {
                        let mut status = CardStatus::from_job(i,j);
                        let name = if runtime == catalog_view::COMFY_RUNTIME { "ComfyUI" } else { "Pinokio" };
                        status.label = format!("{name}: {}",status.label);
                        return Some(status);
                    }
                }
            }
        }
        None
    }

    fn catalog_action(&self, index: usize) -> (&'static str, Option<Action>) {
        let e = &self.entries[index];
        if let Some(skill) = skills::find(&e.id) {
            if self.jobs.iter().any(|j| !j.finished && j.install == Some(index)) { return ("Queued…",None); }
            if self.skill_rx.is_some() { return ("Please wait…",None); }
            let state = skills::shared_status(&self.root,skill);
            if e.id == "browser-use" && state != skills::Status::Conflict && installer::browser_cli(&self.root).is_none() {
                return (if state == skills::Status::Absent { "Install" } else { "Repair" },Some(Action::SkillUpdate(skill)));
            }
            return match state {
                skills::Status::Enabled | skills::Status::Disabled => ("",None),
                skills::Status::Absent => ("Install",Some(Action::SkillUpdate(skill))),
                skills::Status::Partial => ("Repair",Some(Action::SkillUpdate(skill))),
                skills::Status::Conflict => ("Conflict",(e.id != "browser-use").then_some(Action::Select(index))),
            };
        }
        if self.jobs.iter().any(|j| !j.finished && (j.install==Some(index) || e.files.iter().any(|f|storage::destination(&self.root,e,f).is_some_and(|p|p==j.request.path)))) {
            return ("Queued…",None);
        }
        if let Some(tab) = self.tabs.iter().position(|tab| tab.id == e.id) { return ("Close",Some(Action::CloseTab(tab))); }
        if e.id == "minicpm-ocr" && (!self.ocr_pack_ready() || !self.catalog_item_installed(catalog_view::Item::Entry(index))) {
            return ("Install",Some(Action::Install(index)));
        }
        if installer::audio_model_id(&e.id).is_some() && (!installer::audio_model_ready(&self.root,&self.entries,&e.id) || !self.catalog_item_installed(catalog_view::Item::Entry(index))) {
            return ("Install",Some(Action::Install(index)));
        }
        if let Some(runtime) = catalog_view::required_runtime(e) {
            if !self.runtime_ready(runtime) {
                if self.runtime_pending(runtime) && (self.config.profiles.contains_key(&e.id)
                    || (!installer::supported(&e.id) && e.files.iter().all(|f| storage::destination(&self.root,e,f).is_some_and(|p|p.is_file())))) {
                    return ("Queued…",None);
                }
                // Existing app: add only the missing companion, do not reinstall the app.
                if self.config.profiles.contains_key(&e.id) {
                    if let Some(parent) = self.entries.iter().position(|entry| entry.id == runtime) {
                        return ("Install",Some(Action::Install(parent)));
                    }
                } else if !installer::supported(&e.id) && !e.files.is_empty() {
                    return ("Install",Some(Action::Queue(index,None)));
                }
            }
        }
        // Existing managed agents from earlier releases can repair the missing
        // dependency explicitly, without triggering an installation on launch.
        if self.config.profiles.get(&e.id).is_some_and(|p| p.managed)
            && let Some(runtime) = job_queue::agent_runtime(&e.id)
            && !self.runtime_ready(runtime)
        {
            if self.runtime_pending(runtime) { return ("Queued…",None); }
            if let Some(parent) = self.entries.iter().position(|entry| entry.id == runtime) {
                return ("Install",Some(Action::Install(parent)));
            }
        }
        if e.id == job_queue::LLAMA_RUNTIME && self.config.profiles.contains_key(&e.id) {
            return if self.runtime_ready(&e.id) { ("",None) } else { ("Update",Some(Action::Install(index))) };
        }
        if e.id=="blender-mcp" {
            if self.blender_setup.is_some(){return ("Installing…",None);}
            return if self.catalog_item_installed(catalog_view::Item::Entry(index)) {("Open",Some(Action::Select(index)))} else {("Install",Some(Action::McpBlenderAuto))};
        }
        if e.id == "unreal-mcp" {
            return if self.catalog_item_installed(catalog_view::Item::Entry(index)) {
                ("Open", Some(Action::Select(index)))
            } else {
                ("Install", Some(Action::McpAddUnreal))
            };
        }
        if e.id == "artcraft-suite" {
            return if self.catalog_item_installed(catalog_view::Item::Entry(index)) {
                ("Open", Some(Action::Select(index)))
            } else {
                ("Install", Some(Action::SetupArtcraft(index)))
            };
        }
        if e.id=="rea" && self.config.profiles.contains_key(&e.id) { return ("Open",Some(Action::Select(index))); }
        if self.config.profiles.contains_key(&e.id) { return ("Open",Some(Action::Launch(index))); }
        if installer::supported(&e.id) { return ("Install",Some(Action::Install(index))); }
        if !e.files.is_empty() {
            if e.files.iter().all(|f|storage::destination(&self.root,e,f).is_some_and(|p|p.is_file())) {
                if self.resource_has_details(index) { return ("Open",Some(Action::Select(index))); }
                let folder=e.files.first().and_then(|file| storage::destination(&self.root,e,file)).and_then(|path| path.parent().map(Path::to_owned));
                return ("Folder ↗",folder.map(Action::OpenFolder));
            }
            return (if matches!(e.group.as_str(), "Modelli" | "ComfyUI" | "Pinokio") { "Install" } else { "Download" },Some(Action::Queue(index,None)));
        }
        // Source-only entries have no fake installation action.
        ("",None)
    }

    #[allow(clippy::too_many_arguments)]
    fn card(&mut self,c:&Canvas,r:RECT,art:usize,entry_id:Option<&str>,category:&str,title:&str,desc:&str,
        detail:Option<Action>,source:Option<(&str,Action)>,primary_label:&str,primary:Option<Action>,status:Option<CardStatus>,item:catalog_view::Item) {
        let x=r.left; let y=r.top; let w=r.right-x; let h=r.bottom-y;
        let cover_h=(h-catalog_view::CARD_BODY).max(1);
        let hovered=contains(r,self.hover.0,self.hover.1);
        let fill=if hovered {0x1d1d1d}else{PANEL};
        c.shape(r,8,fill,if hovered{0x606060}else{LINE});
        let cover_bounds=rect(x+5,y+5,w-10,cover_h);
        if let Some(id)=entry_id { c.catalog_cover(cover_bounds,art,category,id,&self.root); }
        else { c.cover(cover_bounds,art,category); }
        let info_y=cover_bounds.bottom+catalog_view::CARD_INFO_GAP;
        let icon_size=catalog_view::CARD_ICON;
        let icon=rect(x+10,info_y,icon_size,icon_size);
        let has_icon=entry_id.is_some_and(|id| c.catalog_icon(icon,id,&self.root,fill));
        let text_x=if has_icon { x+10+icon_size+10 } else { x+10 };
        let text_y=info_y+(icon_size-catalog_view::CARD_TEXT_HEIGHT)/2;
        // Corner controls are inserted before the cover hit: the first hit wins.
        let installed=self.catalog_item_installed(item);
        if let catalog_view::Item::Entry(i)=item {
            if installed && catalog_view::is_mcp_app(&self.entries[i]) {
                let id=self.entries[i].id.as_str();
                let (on,ready)=match id {
                    "rea" => (self.config.link_rea, mcp::rea_status(&self.root,&self.config).is_ok()),
                    "llm-wiki" => (self.config.link_wiki, mcp::wiki_status(&self.root,&self.config).is_ok()),
                    "remotion" => (self.config.link_remotion, remotion_mcp::status(&self.root,&self.config).is_ok()),
                    additional_mcp::N8N | additional_mcp::COMFY | additional_mcp::BROWSER => (
                        additional_mcp::enabled(&self.config, id), additional_mcp::present(&self.root, &self.config, id)),
                    _ => {
                        let names=external_mcp::card_servers(&self.config,id);
                        (names.iter().any(|n|self.config.external_mcp[n].enabled),
                         names.iter().any(|n|external_mcp::validate(n,&self.config.external_mcp[n]).is_ok()))
                    }
                };
                let (tx,tw,_,_)=catalog_view::card_corner_layout(w);
                let bounds=rect(x+tx,y+10,tw,28);
                if ready || on {
                    self.button(c,bounds,if on {"On"}else{"Off"},Action::CatalogMcp(i),if on {1}else{0});
                } else {
                    c.shape(bounds,8,0x1b1b1b,LINE);
                    c.center("Off",bounds,2,MUTED);
                }
            } else if installed && let Some(skill) = skills::find(&self.entries[i].id) {
                let state = skills::shared_status(&self.root,skill);
                // Only complete installed skills can be toggled; repair partial packs first.
                if matches!(state, skills::Status::Enabled | skills::Status::Disabled) && (skill.id != "browser-use" || installer::browser_cli(&self.root).is_some()) {
                    let on = state == skills::Status::Enabled;
                    let (tx,tw,_,_) = catalog_view::card_corner_layout(w);
                    let bounds = rect(x+tx,y+10,tw,28);
                    if self.skill_busy() {
                        c.shape(bounds,8,0x1b1b1b,LINE);
                        c.center(if on {"On"} else {"Off"},bounds,2,MUTED);
                    } else {
                        self.button(c,bounds,if on {"On"}else{"Off"},Action::SkillToggle(skill,!on),if on {1}else{0});
                    }
                }
            }
        }
        if installed {
            let (_,_,ux,uw)=catalog_view::card_corner_layout(w);
            self.button(c,rect(x+ux,y+10,uw,28),"×",Action::CatalogUninstall(item),0);
        }
        // Cover, icon and title open the resource modal. Buttons keep their own actions.
        if let Some(action) = detail {
            self.hits.push(Hit{bounds:rect(x+5,y+5,w-10,info_y+icon_size+4-(y+5)),action});
        }
        c.label(title,text_x,text_y,r.right-text_x-10,23,3,WHITE);
        c.label(desc,text_x,text_y+23,r.right-text_x-10,19,0,MUTED);
        let bw=((w-26)/2).min(128);
        let action_y=r.bottom-catalog_view::CARD_ACTION_BOTTOM;
        if let Some(status)=status {
            // Hide the source action during active work, including queued and
            // cancelling jobs. Restore it for a completed failed attempt.
            let mut status_x=x+9;
            if status.retry.is_some() {
                if let Some((label,action))=source {
                    let sw=bw.min(64);
                    self.button(c,rect(x+9,action_y,sw,27),label,action,0);
                    status_x+=sw+8;
                }
            }
            let status_w=(r.right-9-status_x).max(1);
            if let Some(i)=status.retry {
                // Pack retries requeue all missing files; individual jobs retry
                // in place, preserving dependency and cancellation handling.
                let retry = match primary { Some(Action::QueuePack(p)) => Action::QueuePack(p), _ => Action::Retry(i) };
                self.button_with_label(c,rect(status_x,action_y,status_w,27),&format!("{} · Retry",status.label),retry,0,2);
            } else {
                let label_h=if status.percent.is_some() {22} else {27};
                c.center(&status.label,rect(status_x,action_y,status_w,label_h),0,WHITE);
                if let Some(p)=status.percent {
                    c.fill(rect(status_x,action_y+24,status_w,2),LINE);
                    let filled=status_w*p as i32/100;
                    if filled>0 { c.fill(rect(status_x,action_y+24,filled,2),ACCENT); }
                }
            }
        } else if primary.is_none() && matches!(primary_label,"Queued…" | "Please wait…") {
            // Some pending dependencies and skill operations have no card job yet.
            c.center(primary_label,rect(x+9,action_y,(w-18).max(1),27),0,WHITE);
        } else {
            if let Some((label,action))=source { self.button(c,rect(x+9,action_y,bw,27),label,action,0); }
            let bounds = rect(r.right-9-bw,action_y,bw,27);
            if let Some(action)=primary {
                let weight = (!installed && primary_label != "Open").then(|| {
                    self.remaining_download_weight(&action).or_else(|| {
                        use catalog_view::CatalogWeight::*;
                        catalog_view::catalog_weight(&self.entries, item).map(|value| match value {
                            Size(bytes) | Estimate(bytes) => rounded_disk_size(bytes, false),
                            Minimum(bytes) => {
                                let size = rounded_disk_size(bytes, true);
                                if entry_id == Some("blender-mcp") {
                                    size.trim_start_matches('≥').to_owned()
                                } else {
                                    size
                                }
                            }
                        })
                    })
                }).flatten();
                self.weighted_button(c,bounds,primary_label,weight.as_deref(),action,1);
            } else if !primary_label.is_empty() {
                c.center(primary_label,bounds,0,MUTED);
            }
        }
    }

    fn catalog_pack_screen(&mut self,c:&Canvas,left:i32,right:i32,p:usize) -> i32 {
        let variants = catalog_view::llm_variants(p);
        let mut file_heading_y = 78;
        if variants.iter().any(|preset| preset.required().all(|id| self.llm_file_ready(id))) {
            c.label("Context (tokens)", left, 78, right-left, 27, 2, WHITE);
            let contexts = catalog_view::LLM_CONTEXTS;
            let gap = 6;
            let bw = ((right-left-gap*(contexts.len() as i32-1))/contexts.len() as i32).min(106);
            for (i, &context) in contexts.iter().enumerate() {
                self.button(c, rect(left+i as i32*(bw+gap), 109, bw, 32), &format!("{}K", context/1024), Action::LlmContext(p, context), if atomic_router::context(&self.config,p) == context {2} else {0});
            }
            let engine_pending = self.runtime_pending(job_queue::LLAMA_RUNTIME);
            let engine_ready = !engine_pending && self.runtime_ready(job_queue::LLAMA_RUNTIME);
            let mut y = 145;
            if !engine_ready && !engine_pending && let Some(index) = self.entries.iter().position(|e| e.id == job_queue::LLAMA_RUNTIME) {
                let label = if self.config.profiles.contains_key(job_queue::LLAMA_RUNTIME) { "Update llama.cpp" } else { "Install llama.cpp" };
                self.button(c, rect(left,y+4,(right-left).min(200),32), label, Action::Install(index), 0);
                y += 40;
            } else if self.router_in_use() {
                c.label("The context size takes effect when the router next starts.", left, y+2, right-left, 26, 0, MUTED);
                y += 30;
            }
            file_heading_y = y+12;
        }
        let pack_files = catalog_view::pack_files(&self.entries,p);
        let show_pack = !matches!(p, 1 | 2) && pack_files.len() > 1 && pack_files.iter().copied().any(|(i,f)| {
            storage::destination(&self.root,&self.entries[i],&self.entries[i].files[f]).is_some_and(|path|
                !path.is_file() && !self.jobs.iter().any(|j| !j.finished && j.request.path == path))
        });
        c.label(if variants.is_empty() { "You can also select individual files." } else { "Model files" },left,file_heading_y,if show_pack {(right-left-165).max(0)} else {right-left},28,if variants.is_empty() {0} else {3},if variants.is_empty() {MUTED} else {WHITE});
        if show_pack { self.button(c,rect(right-154,file_heading_y,154,30),"Install pack",Action::QueuePack(p),1); }
        let files_top = file_heading_y+45;
        let end=files_top+pack_files.len() as i32*54;
        for (n, (index, file_index)) in pack_files.into_iter().enumerate() {
            let e=self.entries[index].clone();
            let y=files_top+n as i32*54;
            c.shape(rect(left,y,right-left,48),8,0x1b1b1b,0x1b1b1b);
            let name = if e.files.len() == 1 { &e.name } else { &e.files[file_index].name };
            c.label(name,left+12,y,right-left-250,48,2,WHITE);
            let (label,action)=self.catalog_action(index);
            let action_bounds = rect(right-132,y+8,122,32);
            self.button(c,rect(right-232,y+8,92,32),"Source",Action::FileSource(index,file_index),0);
            if let Some(status)=self.entry_card_status(index) {
                if let Some(i)=status.retry {
                    self.button(c,action_bounds,"Retry",Action::Retry(i),0);
                } else { c.center(&status.label,action_bounds,0,MUTED); }
            } else if action.is_none() && matches!(label,"Queued…" | "Please wait…") {
                c.center(label,action_bounds,0,MUTED);
            } else {
                if matches!(action, Some(Action::Select(_))) {
                    let path = storage::destination(&self.root,&e,&e.files[file_index]);
                    if let Some(folder) = path.and_then(|path| path.parent().map(Path::to_owned)) {
                        self.button(c,action_bounds,"Folder ↗",Action::OpenFolder(folder),0);
                    } else { c.center("Available",action_bounds,0,MUTED); }
                } else if let Some(action)=action {
                    let action = if matches!(action, Action::Queue(..)) { Action::Queue(index, Some(file_index)) } else { action };
                    self.button(c,action_bounds,label,action,1);
                }
                else if !label.is_empty() { c.center(label,action_bounds,0,MUTED); }
            }
        }
        end
    }

    fn comfy_launch_screen(&mut self, c: &Canvas, left: i32, right: i32, index: usize, workflow: Option<usize>) -> i32 {
        use installer::ComfyMode;
        c.label("Launch mode",left,78,right-left,28,3,WHITE);
        let rows_top=if let Some(i) = workflow {
            c.label(storage::WORKFLOWS[i].0,left,108,right-left,24,1,MUTED);
            140
        } else { 112 };

        let row_height = 48;
        let row_pitch = row_height + 10;
        for (i, mode) in [ComfyMode::Normal, ComfyMode::Kitchen].into_iter().enumerate() {
            let y = rows_top + i as i32 * row_pitch;
            c.shape(rect(left,y,right-left,row_height),8,0x1b1b1b,0x1b1b1b);
            c.label(mode.label(), left+12, y, right-left-160, row_height, 2, WHITE);
            self.button(c, rect(right-130, y+(row_height-32)/2, 116, 32), "Launch", Action::LaunchComfy(index, mode, workflow), 1);
        }
        let end=rows_top+2*row_pitch;
        let back = workflow.and_then(catalog_view::workflow_owner)
            .and_then(|id| self.entries.iter().position(|entry| entry.id == id))
            .map_or(Action::Page(0), Action::Select);
        self.button(c,rect(left,end,110,32),"Cancel",back,0);
        end+38
    }

    fn resource_show_files(&self, e: &Entry, has_card: bool) -> bool {
        // Managed installers own their dependencies. Only model packs and
        // hidden/related resources retain their individual file selectors.
        !installer::supported(&e.id) && !e.files.is_empty()
            && (!has_card || e.files.len() > 1)
    }

    fn integration_has_details(&self, e: &Entry) -> bool {
        match e.id.as_str() {
            ocr::ID => self.config.profiles.get(ocr::ID).is_some_and(|profile| profile.managed),
            "blender-mcp" | "unreal-mcp" | "artcraft-suite" => true,
            "rea" => mcp::rea_status(&self.root,&self.config).is_ok(),
            "llm-wiki" => mcp::wiki_status(&self.root,&self.config).is_ok(),
            "remotion" => remotion_mcp::status(&self.root,&self.config).is_ok(),
            id @ (additional_mcp::N8N | additional_mcp::COMFY | additional_mcp::BROWSER) =>
                additional_mcp::present(&self.root, &self.config, id),
            "deepseek-harness" | "atomic-agent" => self.config.profiles.contains_key(&e.id),
            "bolt-diy" => self.bolt_recipe_update_available(),
            _ => false,
        }
    }

    fn bolt_recipe_update_available(&self) -> bool {
        self.config.profiles.get("bolt-diy").is_some_and(|profile| {
            profile.managed && !installer::has_current_version(&self.root, "bolt-diy", profile)
        }) && !self.tabs.iter().any(|tab| tab.id == "bolt-diy")
    }

    // Visible catalog entries open details only for actual extra controls.
    pub(super) fn resource_has_details(&self, index: usize) -> bool {
        let e = &self.entries[index];
        if matches!(e.id.as_str(), additional_mcp::N8N | additional_mcp::COMFY | additional_mcp::BROWSER) {
            return self.integration_has_details(e);
        }
        if matches!(e.id.as_str(), "blender-mcp" | "unreal-mcp" | "artcraft-suite") {
            return self.catalog_item_installed(catalog_view::Item::Entry(index));
        }
        if let Some(skill) = skills::find(&e.id) {
            return e.id != "browser-use" && skills::shared_status(&self.root,skill) == skills::Status::Conflict;
        }
        if e.id == catalog_view::COMFY_RUNTIME || installer::audio_model_id(&e.id).is_some() { return false; }
        let has_card = catalog_view::items(&self.entries,"Tutti","",storage::WORKFLOWS)
            .contains(&catalog_view::Item::Entry(index));
        let managed = self.config.profiles.get(&e.id).is_some_and(|p| p.managed);
        let active = self.jobs.iter().any(|job| job.install == Some(index) && !job.finished);
        self.integration_has_details(e)
            || !catalog_view::workflow_indexes(&e.id).is_empty()
            || catalog_view::related(&e.id).iter().any(|id| self.entries.iter().any(|entry| entry.id == *id))
            || (!has_card && (active || (installer::supported(&e.id) && !managed)
                || (e.group == "App" && e.id != job_queue::LLAMA_RUNTIME && self.config.profiles.contains_key(&e.id))))
            || self.resource_show_files(e,has_card)
            || (!installer::supported(&e.id) && !prepared_versions(&self.root,&e.id).is_empty())
    }

    fn catalog_workflow_installed(&self, index: usize) -> bool {
        let (_, filename) = storage::WORKFLOWS[index];
        if !self.root.join("Config/Workflows").join(filename).is_file() {
            return false;
        }
        if let Some((id, subset)) = storage::workflow_models(index) {
            return self.entries.iter().find(|entry| entry.id == id).is_some_and(|entry| {
                !entry.files.is_empty() && (subset.is_empty() || subset.iter().all(|&i| i < entry.files.len()))
                    && entry.files.iter().enumerate().filter(|(i, _)| subset.is_empty() || subset.contains(i))
                        .all(|(_, file)| storage::destination(&self.root, entry, file).is_some_and(|path| {
                            path.is_file() && !self.jobs.iter().any(|job| !job.finished && job.request.path == path)
                        }))
            });
        }
        self.model_scanned && self.workflow_error.is_none()
            && workflow::not_in_inventory(&self.workflow_requirements, &self.model_files).is_empty()
    }

    fn details(&mut self, c: &Canvas, left: i32, right: i32, h: i32, index: usize, all: bool) -> i32 {
        let e = self.entries[index].clone();
        if e.id == additional_mcp::BROWSER && self.integration_has_details(&e) {
            return self.integration_controls(c, left, right, 78, &e.id);
        }
        let has_card = catalog_view::items(&self.entries,"Tutti","",storage::WORKFLOWS)
            .contains(&catalog_view::Item::Entry(index));
        if let Some(skill) = skills::find(&e.id) {
            let mut y=78;
            if skills::shared_status(&self.root,skill) == skills::Status::Conflict {
                c.label("The skill copies conflict. Resolve the file differences before syncing.",left,y,right-left,28,1,MUTED);
                y+=34;
            }
            return y;
        }
        let mut list_y = 78;
        let mut action_x = left;
        let active = self.jobs.iter().any(|job| job.install == Some(index) && !job.finished);
        let managed = self.config.profiles.get(&e.id).is_some_and(|p| p.managed);
        // Hidden/related resources still need a way to install from this view.
        if !has_card && installer::supported(&e.id) && !active && !managed {
            self.button(c,rect(action_x,list_y,130,34),"Install",Action::Install(index),1);
            action_x += 138;
        } else if !has_card && active {
            c.label("Installing…",action_x,list_y,190,34,1,MUTED);
            action_x += 198;
        }
        if e.group == "App" {
            if !has_card && e.id != job_queue::LLAMA_RUNTIME && self.config.profiles.contains_key(&e.id) {
                self.button(c,rect(action_x,list_y,79,34),"Open",Action::Launch(index),1);
                action_x += 87;
            }
            if !has_card && managed && !active {
                self.button(c,rect(action_x,list_y,130,34),"Uninstall",Action::Uninstall(index),0);
                action_x += 138;
            }
        }
        if action_x > left { list_y += 46; }
        let related: Vec<_> = catalog_view::related(&e.id).iter()
            .filter_map(|id| self.entries.iter().position(|entry| entry.id == *id)).collect();
        if self.integration_has_details(&e) {
            list_y = self.integration_controls(c,left,right,list_y,&e.id);
        }
        let mut actions: Vec<(&str, Action)> = Vec::new();
        if self.runtime_ready(catalog_view::COMFY_RUNTIME) {
            actions.extend(catalog_view::workflow_indexes(&e.id).iter().copied()
                .filter(|&i| self.catalog_workflow_installed(i))
                .map(|i| (storage::WORKFLOWS[i].0, Action::LaunchWorkflow(i))));
        }
        if !actions.is_empty() {
            c.label("Workflow", left, list_y, right-left, 28, 3, WHITE);
            let width = ((right-left-8*(actions.len() as i32-1))/actions.len() as i32).min(320).max(1);
            for (n,(label,action)) in actions.into_iter().enumerate() {
                self.button(c,rect(left+n as i32*(width+8),list_y+32,width,34),label,action,0);
            }
            list_y += 76;
        }
        for index in related {
            let name = self.entries[index].name.clone();
            self.button(c,rect(left,list_y,(right-left).min(320),32),&name,Action::Select(index),0);
            list_y += 40;
        }
        let hidden_recipe_update = !has_card && managed && installer::supported(&e.id)
            && self.config.profiles.get(&e.id).is_some_and(|profile| !installer::has_current_version(&self.root,&e.id,profile));
        if !active && (hidden_recipe_update || (e.id == "bolt-diy" && self.bolt_recipe_update_available())) {
            self.button(c,rect(left,list_y,190,31),"Update recipe",Action::Install(index),1);
            list_y += 40;
        }
        // Single downloads on visible cards are not repeated in the modal.
        // Retain file controls for multiple files, hidden entries and preparation.
        let show_files = self.resource_show_files(&e,has_card);
        if show_files {
            c.label("Files",left,list_y,right-left,30,3,WHITE);
            list_y += 36;
            if !has_card && e.files.len() > 1 {
                self.button(c,rect(left,list_y,168,32),"Install pack",Action::Queue(index,None),1);
                list_y += 40;
            }
        }
        let mut y = list_y;
        for (idx, file) in e.files.iter().enumerate().filter(|_| show_files).skip(if all { 0 } else { self.list_offset }) {
            if !all && y + 45 > h - 70 {
                break;
            }
            let path = storage::destination(&self.root, &e, file);
            let installed = path.as_ref().is_some_and(|p| p.is_file());
            c.shape(rect(left,y,right-left,43),8,0x1b1b1b,0x1b1b1b);
            let model = catalog_view::is_model_entry(&e);
            if model {
                self.button(c,rect(right-197,y+7,80,29),"Source",Action::FileSource(index,idx),0);
            }
            c.label(
                &file.name,
                left + 12,
                y + 6,
                right - left - if model { 220 } else { 150 },
                30,
                1,
                WHITE,
            );
            if installed {
                if e.group == "App" && !installer::supported(&e.id) {
                    self.button(
                        c,
                        rect(right - 109, y + 7, 100, 29),
                        "Prepare",
                        Action::Prepare(index, idx),
                        0,
                    );
                } else if let Some(path) = path.and_then(|p| p.parent().map(Path::to_owned)) {
                    self.button(
                        c,
                        rect(right - 109, y + 7, 100, 29),
                        "Folder ↗",
                        Action::OpenFolder(path),
                        0,
                    );
                }
            } else {
                self.button(
                    c,
                    rect(right - 109, y + 7, 100, 29),
                    "Download",
                    Action::Queue(index, Some(idx)),
                    0,
                );
            }
            y += 50;
        }
        let versions = if installer::supported(&e.id) || e.id == "blender-mcp" { Vec::new() } else { prepared_versions(&self.root, &e.id) };
        if !versions.is_empty() && (all || y + 75 < h - 44) {
            c.label("Prepared versions", left, y, right - left, 28, 3, WHITE);
            y += 34;
            for version in versions
                .into_iter()
                .take(if all { usize::MAX } else { ((h - y - 45) / 37).max(0) as usize })
            {
                c.label(
                    &version.file_name().unwrap_or_default().to_string_lossy(),
                    left,
                    y,
                    right - left - 140,
                    31,
                    0,
                    MUTED,
                );
                self.button(
                    c,
                    rect(right - 128, y, 128, 30),
                    "Use version",
                    Action::ChooseVersion(index, version),
                    0,
                );
                y += 37;
            }
        }
        if show_files && !all && e.files.len() > ((h - list_y - 113) / 50).max(1) as usize {
            self.button(
                c,
                rect(right - 70, h - 65, 33, 24),
                "↑",
                Action::ListScroll(-1),
                0,
            );
            self.button(
                c,
                rect(right - 34, h - 65, 33, 24),
                "↓",
                Action::ListScroll(1),
                0,
            );
        }
        y+8
    }

    fn profile_screen(&mut self, c: &Canvas, left: i32, right: i32, h: i32, index: Option<usize>) {
        let title = index
            .map(|i| self.entries[i].name.clone())
            .unwrap_or_else(|| "Connect a service".into());
        self.button(
            c,
            rect(left, 76, 105, 26),
            "← Back",
            index.map(Action::Select).unwrap_or(Action::Page(3)),
            0,
        );
        c.label(&title, left, 107, right - left, 55, 5, WHITE);
        c.label(
            "Enter a local executable, a web address, or both.",
            left,
            169,
            right - left,
            25,
            1,
            MUTED,
        );
        let width = (right - left - 131).max(150);
        for (i, label) in [
            "Name",
            "Program (.exe)",
            "Arguments",
            "Working folder",
            "Web address",
            "Path to verify",
            "Text or ConPTY",
        ]
        .into_iter()
        .enumerate()
        {
            let y = 214 + i as i32 * 43;
            c.label(label, left, y, 125, 32, 2, MUTED);
            box_field(
                c,
                rect(left + 131, y, width - if i == 1 { 82 } else { 0 }, 32),
            );
        }
        self.button(
            c,
            rect(right - 74, 257, 74, 32),
            "Browse…",
            Action::BrowseProgram,
            0,
        );
        let y = (535).min(h - 72);
        self.button(
            c,
            rect(left, y, 112, 35),
            "Save profile",
            Action::SaveProfile,
            1,
        );
    }

    fn settings(&mut self, c: &Canvas, left: i32, right: i32, h: i32) {
        self.page_title(c, left, right, "Account");
        let bottom = h - 44;
        let height = (bottom - SETTINGS_TOP).max(1);
        self.settings_height = height;
        self.settings_max = settings_max_scroll(h, !self.config_valid, self.chatgpt.is_some());
        self.settings_scroll = self.settings_scroll.clamp(0, self.settings_max);
        let scroll = self.settings_scroll;
        let right_edge = right - 16;
        let w = right_edge - left;
        let x = left + 16 + ACCOUNT_ICON_SIZE + ACCOUNT_ICON_GUTTER;
        let r = right_edge - 16;
        let inner = (r - x).max(1);
        let viewport = rect(left, SETTINGS_TOP, w, height);
        let saved = c.clip(viewport);
        let hit_start = self.hits.len();
        let y=settings_account_top(!self.config_valid)-scroll;
        box_field(c,rect(left,y,w,settings_account_height(self.chatgpt.is_some())));
        let status=if self.chatgpt_rx.is_some(){"Authorizing in your browser…".to_owned()}else if let Some(s)=&self.chatgpt{format!("{} · Connected",s.email())}else{"Not connected".into()};
        account_header(c, x, y, inner, AccountIcon::ChatGpt, "ChatGPT account", &status);
        let (label, action, style) = settings_account_action(self.chatgpt_rx.is_some(), self.chatgpt.is_some());
        let usage_width = ((inner - 8) / 2).clamp(1, 105);
        let button_width = (inner - usage_width - 8).clamp(1, 140);
        self.button(c,rect(x,y+70,button_width,32),label,action,style);
        self.button(c,rect(x+button_width+8,y+70,usage_width,32),"Usage ↗",Action::AccountUsage("https://chatgpt.com/settings/usage"),0);
        if let Some(service)=&self.chatgpt {
            let selected=service.connection().preferred_model(&self.config).map(|m|m.slug.clone());
            let label=selected.unwrap_or_else(|| if self.config.chatgpt_default.is_empty() { "Automatic".into() } else { "Unavailable · choose again".into() });
            c.label("Default model",x,y+116,inner,24,2,WHITE);
            self.button(c,rect(x,y+143,inner.min(380).max(1),32),&format!("{label}  ▾"),Action::ChatGptDefault,0);
        }
        let mut top = y + settings_account_height(self.chatgpt.is_some());
        for agent in cloud_agents::AGENTS {
            use cloud_agents::Operation::{Login, Logout, Open};
            let card = top + 8;
            box_field(c, rect(left, card, w, CLOUD_AGENT_CARD_HEIGHT - 8));
            let index = agent as usize;
            let connected = agent.connected(&self.root) && agent.executable(&self.root, &self.config).is_some();
            let session = self.cloud_agent_sessions[index].as_ref().map(|(_, operation)| *operation);
            let installing = self.cloud_agent_installs[index].is_some();
            let status = match (installing, session, connected) {
                (true, _, _) => "Installing…",
                (_, Some(Login), _) => "Signing in through your browser…",
                (_, Some(Logout), _) => "Signing out…",
                (_, Some(Open), _) => "Window open",
                (_, _, true) => "Connected",
                _ => "Not connected",
            };
            let (icon, usage) = match agent {
                cloud_agents::Agent::Claude => (AccountIcon::Claude, "https://claude.ai/settings/usage"),
                cloud_agents::Agent::Grok => (AccountIcon::Grok, "https://grok.com/?_s=usage"),
            };
            account_header(c, x, card, inner, icon, agent.title(), status);
            let mut actions = if installing || session.is_some() {
                Vec::new()
            } else if connected {
                vec![("Open", Action::CloudAgent(agent, Open)), ("Disconnect", Action::CloudAgent(agent, Logout))]
            } else {
                vec![("Connect", Action::CloudAgent(agent, Login))]
            };
            let usage_index = actions.len();
            actions.push(("Usage ↗", Action::AccountUsage(usage)));
            let count = actions.len() as i32;
            let button_width = ((inner - (count - 1) * 8) / count).clamp(1, 128);
            for (index, (label, action)) in actions.into_iter().enumerate() {
                self.button(c, rect(x + index as i32 * (button_width + 8), card + 63, button_width, 32),
                    label, action, u8::from(index == 0 && index != usage_index));
            }
            top += CLOUD_AGENT_CARD_HEIGHT;
        }
        let card = top + 8;
        box_field(c, rect(left, card, w, CLOUD_AGENT_CARD_HEIGHT - 8));
        let connected = higgsfield::oauth::connected(&self.root);
        let (status, label, action) = self.higgsfield_account(connected);
        account_header(c, x, card, inner, AccountIcon::Higgsfield, "Higgsfield", status);
        let show_toggle = connected && self.higgsfield_login.is_none();
        let button_count = if show_toggle { 3 } else { 2 };
        let button_width = ((inner - (button_count - 1) * 8) / button_count).clamp(1, 128);
        self.button(c, rect(x, card + 63, button_width, 32), label, action, u8::from(!connected));
        self.button(c, rect(x + button_width + 8, card + 63, button_width, 32), "Usage ↗",
            Action::AccountUsage("https://higgsfield.ai/me/settings"), 0);
        if show_toggle {
            let label = if self.config.link_higgsfield { "Turn off MCP" } else { "Turn on MCP" };
            self.button(c, rect(x + 2 * (button_width + 8), card + 63, button_width, 32), label, Action::LinkAgent(7), 0);
        }
        top += CLOUD_AGENT_CARD_HEIGHT;
        if !self.config_valid {
            self.button(c, rect(left + 16, top + 8, 184, 32), "Restore configuration…", Action::Restore, 0);
        }

        c.restore(saved);
        // Never allow clipped buttons to intercept the title or footer.
        let mut clipped=self.hits.split_off(hit_start);
        for hit in &mut clipped {
            hit.bounds.top=hit.bounds.top.max(viewport.top);
            hit.bounds.bottom=hit.bounds.bottom.min(viewport.bottom);
            hit.bounds.left=hit.bounds.left.max(viewport.left);
            hit.bounds.right=hit.bounds.right.min(viewport.right);
        }
        self.hits.extend(clipped.into_iter().filter(|hit| hit.bounds.left<hit.bounds.right && hit.bounds.top<hit.bounds.bottom));
        if self.settings_max>0 {
            let track=rect(right-9,SETTINGS_TOP,7,height);
            c.shape(track,4,0x222222,0x222222);
            let thumb_h=((height as i64*height as i64)/(height as i64+self.settings_max as i64)) as i32;
            let thumb_h=thumb_h.max(24).min(height);
            let ty=SETTINGS_TOP+((height-thumb_h) as i64*scroll as i64/self.settings_max as i64) as i32;
            c.shape(rect(right-9,ty,7,thumb_h),4,0x777777,0x777777);
            self.catalog_bar=Some((rect(right-14,SETTINGS_TOP,14,height),rect(right-14,ty,14,thumb_h)));
            if ty>SETTINGS_TOP {self.hits.push(Hit{bounds:rect(right-14,SETTINGS_TOP,14,ty-SETTINGS_TOP),action:Action::SettingsScroll(-height)});}
            if ty+thumb_h<bottom {self.hits.push(Hit{bounds:rect(right-14,ty+thumb_h,14,bottom-ty-thumb_h),action:Action::SettingsScroll(height)});}
        }
    }

    fn higgsfield_account(&self, connected: bool) -> (&'static str, &'static str, Action) {
        if self.higgsfield_login.is_some() {
            ("Authorizing in your browser…", "Cancel", Action::HiggsfieldConnect)
        } else if connected {
            ("Connected", "Disconnect", Action::HiggsfieldDisconnect)
        } else {
            ("Not connected", "Connect", Action::HiggsfieldConnect)
        }
    }

    fn external_mcp_row(&mut self,c:&Canvas,left:i32,right:i32,mut at:i32,name:&str,label:&str,create:Option<Action>)->i32 {
        let spec=self.config.external_mcp.get(name).cloned();
        let ready=spec.as_ref().is_some_and(|s| external_mcp::validate(name,s).is_ok());
        let on=spec.as_ref().is_some_and(|s| s.enabled);
        c.label(label,left,at,right-left,30,3,WHITE); at+=34;
        match spec {
            None => {
                c.label("Not configured",left,at,right-left,24,1,MUTED); at+=30;
                if let Some(action)=create { self.button(c,rect(left,at,160,31),"Set up endpoint",action,1); at+=40; }
            }
            Some(_) => {
                let status=if ready { if on { "Enabled" } else { "Off" } } else { "Invalid configuration" };
                c.label(status,left,at,right-left,24,1,if ready { if on { GREEN } else { MUTED } } else { 0xff9a6b }); at+=26;
                self.button(c,rect(left,at,104,31),"Check",Action::McpCheck(format!("ext-{name}")),0);
                if let Some(action)=create { self.button(c,rect(left+114,at,160,31),"Reconnect endpoint",action,0); }
                at+=40;
            }
        }
        at
    }

    fn artcraft_rows(&mut self,c:&Canvas,left:i32,right:i32,mut at:i32)->i32 {
        c.label("CLI configuration",left,at,right-left,30,3,WHITE); at+=34;
        self.button(c,rect(left,at,116,31),"Detect CLI",Action::McpDetectArtcraft,0);
        self.button(c,rect(left+126,at,116,31),"Choose CLI",Action::McpCli(true),1);
        at+=42;
        let rows:Vec<(String,peartolauncher::ExternalMcp)>=self.config.external_mcp.iter().filter(|(name,spec)| external_mcp::is_artcraft(name, spec)).map(|(n,s)|(n.clone(),s.clone())).collect();
        if rows.is_empty() {
            c.label("No ArtCraft CLI configured.",left,at,right-left,24,1,MUTED); at+=28;
            return at;
        }
        let multiple=rows.len()>1;
        for (name,spec) in rows {
            let ready=external_mcp::validate(&name,&spec).is_ok();
            let on=spec.enabled;
            c.label(&format!("{} · {}",name, if ready { if on {"enabled"} else {"off"} } else {"invalid"}),left,at,right-left,24,1,WHITE); at+=26;
            self.button(c,rect(left,at,104,31),"Check",Action::McpCheck(format!("ext-{name}")),0);
            if multiple {
                self.button(c,rect(left+114,at,108,31),if on {"Turn off"} else {"Enable"},Action::McpToggle(name.clone()),if on {0}else{1});
                self.button(c,rect(left+232,at,110,31),"Remove",Action::McpRemove(name.clone()),0);
            }
            at+=40;
        }
        at
    }

    fn integration_controls(&mut self,c:&Canvas,left:i32,right:i32,y:i32,id:&str)->i32 {
        let w=right-left;
        let mut at=y;
        if id == ocr::ID {
            let variant = ocr::Variant::for_config(&self.config);
            let pending = self.ocr_install_pending();
            let label_width = (w / 2).min(178);
            let control_width = (w - label_width).min(240);
            c.label("OCR model", left, at, label_width, 31, 2, WHITE);
            let model = rect(left + label_width, at, control_width, 31);
            if pending { c.center(variant.name, model, 2, MUTED); }
            else { self.button(c, model, &format!("{} ▾", variant.name), Action::OcrModel, 0); }
            at += 39;
            c.label("Acceleration", left, at, label_width, 31, 2, WHITE);
            let acceleration = if self.config.ocr_no_dspark { "Standard" } else { "DSpark" };
            let bounds = rect(left + label_width, at, control_width, 31);
            if pending { c.center(acceleration, bounds, 2, MUTED); }
            else { self.button(c, bounds, &format!("{acceleration} ▾"), Action::OcrAcceleration, 0); }
            at += 42;
            if pending {
                c.label("Installing…", left, at, w, 30, 1, MUTED);
                at += 38;
            } else if !self.ocr_pack_ready() && let Some(index) = self.entries.iter().position(|entry| entry.id == id) {
                self.button(c, rect(left, at, 144.min(w), 31), "Install", Action::Install(index), 1);
                at += 40;
            }
        } else if id == additional_mcp::N8N {
            c.label("n8n MCP",left,at,w,30,3,WHITE); at+=36;
            self.button(c,rect(left,at,174,31),"Connect copied token",Action::McpN8nToken,0);
            if additional_mcp::has_n8n_token(&self.root) {
                self.button(c,rect(left+184,at,140,31),"Check MCP",Action::McpCheck(id.into()),0);
            }
            at+=40;
        } else if id == additional_mcp::COMFY {
            c.label("ComfyUI MCP",left,at,w,30,3,WHITE); at+=36;
            if self.comfy_mcp_setup.is_some() {
                c.label("Installing…",left,at,w,31,1,MUTED);
            } else if additional_mcp::comfy_installed(&self.root) {
                self.button(c,rect(left,at,140,31),"Check MCP",Action::McpCheck(id.into()),0);
            }
            if self.comfy_mcp_setup.is_some() || additional_mcp::comfy_installed(&self.root) { at+=40; }
        } else if matches!(id,"rea"|"llm-wiki"|"remotion"|additional_mcp::BROWSER) {
            c.label("MCP configuration",left,at,w,30,3,WHITE); at+=36;
            self.button(c,rect(left,at,140,31),"Check MCP",Action::McpCheck(id.to_owned()),0);
            at+=40;
        } else if id=="blender-mcp" {
            if self.blender_setup.is_some(){c.label("Installing…",left,at,w,31,1,MUTED);at+=40;}
            else {
                self.button(c,rect(left,at,166,31),"Choose Blender folder",Action::McpBlenderAuto,1);
                if let Some(exe)=self.config.external_mcp.get("blender").map(|s|s.blender_exe.clone()).filter(|s|!s.is_empty()) {
                    self.button(c,rect(left+176,at,130,31),"Open Blender",Action::OpenFile(PathBuf::from(exe)),0);
                }
                at+=42;
            }
            at=self.external_mcp_row(c,left,right,at,"blender","Blender server",None);
        } else if id=="unreal-mcp" {
            at=self.external_mcp_row(c,left,right,at,"unreal-mcp","Unreal server",Some(Action::McpAddUnreal));
        } else if id=="artcraft-suite" {
            at=self.artcraft_rows(c,left,right,at);
        } else if id=="deepseek-harness" {
            c.label("Hybrid mode",left,at,w-132,31,3,WHITE);
            self.button(c,rect(right-124,at,124,31),if self.config.dsh_hybrid {"Enabled"} else {"Disabled"},Action::DshHybrid(0),if self.config.dsh_hybrid {2}else{0});
            at+=38;
            if self.config.dsh_hybrid {
                c.label("Orchestrator",left,at,w/3,31,1,MUTED);
                let lead=self.config.dsh_hybrid_cloud.clone();
                c.label(&lead,left+w/3,at,w-w/3-110,31,2,WHITE);
                self.button(c,rect(right-100,at,100,31),"Change ▾",Action::DshHybrid(1),0); at+=36;
                c.label("Local worker",left,at,w/3,31,1,MUTED);
                let worker=self.config.dsh_hybrid_worker.clone();
                c.label(&worker,left+w/3,at,w-w/3-110,31,2,WHITE);
                self.button(c,rect(right-100,at,100,31),"Change ▾",Action::DshHybrid(2),0); at+=36;
            }

            if self.config.link_local {
                c.label("Previous local connection",left,at,w-184,31,1,MUTED);
                self.button(c,rect(right-180,at,180,31),"Disable local connection",Action::LinkAgent(3),0);
                at+=40;
            }
        } else if id=="atomic-agent" {
            c.label("Fusion mode",left,at,w-132,31,3,WHITE);
            self.button(c,rect(right-124,at,124,31),if self.config.atomic_fusion {"Enabled"} else {"Disabled"},Action::AtomicFusion(0),if self.config.atomic_fusion {2}else{0}); at+=38;
            if self.config.atomic_fusion {
                c.label("Orchestrator",left,at,w/3,31,1,MUTED);
                let lead=self.config.atomic_fusion_cloud.clone();
                c.label(&lead,left+w/3,at,w-w/3-110,31,2,WHITE);
                self.button(c,rect(right-100,at,100,31),"Change ▾",Action::AtomicFusion(1),0); at+=36;
                c.label("Local worker",left,at,w/3,31,1,MUTED);
                let worker=self.config.atomic_fusion_worker.clone();
                c.label(&worker,left+w/3,at,w-w/3-110,31,2,WHITE);
                self.button(c,rect(right-100,at,100,31),"Change ▾",Action::AtomicFusion(2),0); at+=36;
                c.label(&format!("Worker context: {}K · change in model details",atomic_router::alias_context(&self.config,&worker)/1024),left,at,w,25,1,MUTED); at+=30;
                let output=self.config.fusion_output();
                let effective=output.min(atomic_router::alias_context(&self.config,&worker)/2);
                let settings=[
                    ("Requested workers",self.config.fusion_workers().to_string(),3),
                    ("Time per worker",format!("{} min",self.config.fusion_minutes()),4),
                    ("Output tokens per step",if effective==output {output.to_string()} else {format!("{effective} / {output}")},5),
                ];
                for (label,value,action) in settings {
                    c.label(label,left,at,w-116,31,1,WHITE);
                    self.button(c,rect(right-108,at,108,31),&format!("{value} ▾"),Action::AtomicFusion(action),0); at+=36;
                }
            }
        }
        at+8
    }

    fn installation_cards(&self, visible_jobs: &[usize]) -> Vec<InstallationCard> {
        let mut cards: Vec<_> = visible_jobs.iter().filter_map(|&index| {
            let job = &self.jobs[index];
            if job.finished { return None; }
            let entry = job.install.map(|i| &self.entries[i]);
            let progress = job.total.and_then(|total| catalog_status::percent(job.received, total));
            Some(InstallationCard {
                title: entry.map_or_else(|| job.request.label.clone(), |entry| catalog_view::card_title(entry).into()),
                status: catalog_status::phase_label(&job.phase, progress),
                log: Some(Action::LogFile(entry.map(|entry| format!("{}-install.log", entry.id)))),
                cancel: Some(Action::Cancel(index)),
            })
        }).collect();
        if self.blender_setup.is_some() {
            cards.push(InstallationCard::background("Blender MCP", "Installing…", Some("blender-mcp-install.log")));
        }
        if self.comfy_mcp_setup.is_some() {
            cards.push(InstallationCard::background("ComfyUI MCP", "Installing…", Some("comfy-mcp-install.log")));
        }
        for agent in cloud_agents::AGENTS {
            if self.cloud_agent_installs[agent as usize].is_some() {
                cards.push(InstallationCard::background(agent.title(), "Installing…", None));
            }
        }
        if let Some((entry, _)) = &self.preparing {
            cards.push(InstallationCard::background(catalog_view::card_title(&self.entries[*entry]), "Preparing…", None));
        }
        cards
    }

    fn service_cards(&mut self, c: &Canvas, left: i32, right: i32, rows_y: i32, top: i32, bottom: i32, installing: Vec<InstallationCard>) {
        let (columns, card_width, _) = service_grid(right-left, SERVICE_CARD_HEIGHT);
        if self.tabs.is_empty() && installing.is_empty() {
            box_field(c, rect(left, rows_y, right-left, 76));
            c.center("No services open.", rect(left, rows_y, right-left, 76), 1, MUTED);
            return;
        }
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .map(|t| {
                let cpu = t
                    .cpu_load
                    .map(|v| format!("{:.1}%", v * 100.0))
                    .unwrap_or_else(|| "N/A".into());
                let ram = t.ram.map(size).unwrap_or_else(|| "N/A".into());
                let metrics = self
                    .gpu
                    .as_ref()
                    .zip(t.process.as_ref())
                    .map(|(gpu, process)| (gpu, process.pid()));
                let vram = metrics
                    .and_then(|(gpu, pid)| gpu.process_vram.get(&pid))
                    .copied()
                    .map(size)
                    .unwrap_or_else(|| "unavailable".into());
                let gpu = metrics
                    .and_then(|(gpu, pid)| gpu.process_gpu.get(&pid))
                    .map(|percent| format!("{percent:.1}%"))
                    .unwrap_or_else(|| "unavailable".into());
                (t.title.clone(), t.status.clone(), cpu, ram, gpu, vram)
            })
            .collect();
        for (position, (title, status, cpu, ram, gpu, vram)) in tabs.into_iter().enumerate() {
            let i = position;
            let x = left + (position % columns) as i32 * (card_width + SERVICE_CARD_GAP);
            let y = rows_y + (position / columns) as i32 * (SERVICE_CARD_HEIGHT + SERVICE_CARD_GAP);
            if y + SERVICE_CARD_HEIGHT <= top || y >= bottom { continue; }
            box_field(c, rect(x, y, card_width, SERVICE_CARD_HEIGHT));
            c.label(&title, x+16, y+6, card_width-32, 26, 3, WHITE);
            c.label(&status, x+16, y+32, card_width-32, 21, 1, MUTED);
            c.label(&format!("CPU {cpu}  ·  RAM {ram}"), x+16, y+56, card_width-32, 19, 0, MUTED);
            c.label(&format!("GPU {gpu}  ·  VRAM {vram}"), x+16, y+75, card_width-32, 19, 0, MUTED);
            self.button(c, rect(x+card_width-176, y+97, 76, 30), "Open", Action::Tab(i), 0);
            self.button(c, rect(x+card_width-92, y+97, 76, 30), "Close", Action::Stop(i), 0);
        }
        for (offset, card) in installing.into_iter().enumerate() {
            let position = self.tabs.len() + offset;
            let x = left + (position % columns) as i32 * (card_width + SERVICE_CARD_GAP);
            let y = rows_y + (position / columns) as i32 * (SERVICE_CARD_HEIGHT + SERVICE_CARD_GAP);
            if y + SERVICE_CARD_HEIGHT <= top || y >= bottom { continue; }
            box_field(c, rect(x, y, card_width, SERVICE_CARD_HEIGHT));
            c.label(&card.title, x+16, y+6, card_width-32, 26, 3, WHITE);
            c.label(&card.status, x+16, y+32, card_width-32, 21, 1, MUTED);
            if let Some(log) = card.log {
                let log_offset = if card.cancel.is_some() { 176 } else { 92 };
                self.button(c, rect(x+card_width-log_offset, y+97, 76, 30), "Log", log, 0);
            }
            if let Some(cancel) = card.cancel {
                self.button(c, rect(x+card_width-92, y+97, 76, 30), "Cancel", cancel, 0);
            }
        }
    }

    fn list_bar(&mut self, c: &Canvas, pane: list_scroll::Pane, track: RECT, total: usize, visible: usize, position: usize) {
        if let Some((top, height)) = list_scroll::thumb(track.bottom-track.top, total, visible, position) {
            let thumb = rect(track.left, track.top+top, track.right-track.left, height);
            let active = self.list_drag.is_some_and(|(p,_)| p == pane) || contains(track,self.hover.0,self.hover.1);
            c.shape(rect(track.left+4, track.top, 7, track.bottom-track.top),4,LINE,LINE);
            let tint = if active { 0xaaaaaa } else { 0x777777 };
            c.shape(rect(track.left+4, thumb.top, 7, height),4,tint,tint);
            self.list_bars.push(ListBar { pane, track, thumb, max: total.saturating_sub(visible) });
        }
    }

    fn downloads(&mut self, c: &Canvas, left: i32, right: i32, h: i32) {
        self.page_title(c, left, right, "Activity");
        let visible_jobs = visible_download_jobs(&self.jobs);
        let installing = self.installation_cards(&visible_jobs);
        let top = 148;
        let bottom = h-44;
        let viewport = (bottom-top).max(1) as usize;
        let warnings: Vec<String> = self.gpu.as_ref().map(|gpu| {
            monitor::driver_requirements(gpu,&self.config).into_iter()
                .filter(|line| !line.contains(" · compatible driver · ")).collect()
        }).unwrap_or_default();
        // Reserve a scrollbar gutter consistently so resizing cannot oscillate the column count.
        let outer_right = right;
        let right = right-18;
        let (columns, _, _) = service_grid(right-left,SERVICE_CARD_HEIGHT);
        let (queue_height, services_height, total) = activity_layout(visible_jobs.len(), self.tabs.len() + installing.len(), columns, warnings.len());
        self.activity_visible = viewport;
        self.activity_max = total.saturating_sub(viewport);
        self.list_offset = self.list_offset.min(self.activity_max);
        let origin = top - self.list_offset as i32;
        let hit_start = self.hits.len();
        let saved = c.clip(rect(left,top,right-left,bottom-top));
        if visible_jobs.is_empty() {
            box_field(c, rect(left, origin, right-left, 76));
            c.center("No activity queued.", rect(left,origin,right-left,76),3,MUTED);
        }
        for (pos,i) in visible_jobs.into_iter().enumerate() {
            let y = origin + pos as i32*69;
            if y+59 <= top || y >= bottom { continue; }
            let j = &self.jobs[i];
            let (finished, failed) = (j.finished, j.failed);
            let phase = catalog_status::phase_detail(&j.phase);
            let text = if let Some(total) = j.total {
                format!(
                    "{} · {} / {}  ({:.0}%)",
                    phase,
                    size(j.received),
                    size(total),
                    100.0 * j.received as f64 / total.max(1) as f64
                )
            } else if j.received > 0 {
                format!("{phase} · {}", size(j.received))
            } else {
                phase.to_owned()
            };
            c.shape(rect(left, y, right - left, 59), 9, PANEL, LINE);
            c.label(
                &j.request.label,
                left + 13,
                y + 4,
                right - left - 205,
                24,
                2,
                WHITE,
            );
            c.label(
                &text,
                left + 13,
                y + 28,
                right - left - 205,
                22,
                0,
                if failed { 0xffad9e } else { MUTED },
            );
            if let Some(total) = j.total {
                let wt = right - left - 26;
                c.fill(rect(left + 13, y + 54, wt, 2), LINE);
                c.fill(
                    rect(
                        left + 13,
                        y + 54,
                        (wt as f64 * j.received as f64 / total.max(1) as f64).clamp(0.0, wt as f64)
                            as i32,
                        2,
                    ),
                    ACCENT,
                );
            }
            let log = j.install.map(|index| format!("{}-install.log", self.entries[index].id));
            let (label, act) = if !finished {
                ("Cancel", Action::Cancel(i))
            } else {
                ("Retry", Action::Retry(i))
            };
            self.button(c, rect(right - 181, y + 13, 80, 30), "Log", Action::LogFile(log), 0);
            self.button(c, rect(right - 91, y + 13, 80, 30), label, act, 0);
        }
        let services_y = origin+queue_height as i32+16;
        c.label("Services",left,services_y,right-left,55,5,WHITE);
        self.service_cards(c,left,right,services_y+65,top,bottom,installing);
        if !warnings.is_empty() {
            let y = services_y+65+services_height as i32+16;
            let warning_h = 44+warnings.len() as i32*20;
            box_field(c,rect(left,y,right-left,warning_h));
            c.label("Hardware compatibility",left+16,y+8,right-left-32,28,3,WHITE);
            for (i,warning) in warnings.iter().enumerate() {
                c.label(warning,left+16,y+38+i as i32*20,right-left-32,20,1,MUTED);
            }
        }
        c.restore(saved);
        // Clipped buttons must not be clickable outside the scroll viewport.
        let tail = self.hits.split_off(hit_start);
        self.hits.extend(tail.into_iter().filter_map(|mut hit| {
            hit.bounds.top = hit.bounds.top.max(top);
            hit.bounds.bottom = hit.bounds.bottom.min(bottom);
            (hit.bounds.top < hit.bounds.bottom).then_some(hit)
        }));
        self.list_bar(c,list_scroll::Pane::Activities,rect(outer_right-14,top,14,bottom-top),total,viewport,self.list_offset);
    }

    fn log_copy_button(&mut self, c: &Canvas, r: RECT, name: &str) {
        self.button(c, r, "", Action::CopyLog(name.to_owned()), 0);
        let fill = if contains(r, self.hover.0, self.hover.1) { 0x222222 } else { 0x1b1b1b };
        let x = r.left + (r.right - r.left - 14) / 2;
        let y = r.top + (r.bottom - r.top - 16) / 2;
        c.shape(rect(x + 4, y, 10, 12), 2, fill, WHITE);
        c.shape(rect(x, y + 4, 10, 12), 2, fill, WHITE);
    }

    fn log_source_row(&mut self, c: &Canvas, bounds: RECT, name: &str, active: bool) {
        let launcher = name == "launcher.log";
        let control = 26;
        let gap = 4;
        let controls_w = if launcher { 0 } else { control * 2 + gap * 3 };
        let select = rect(bounds.left,bounds.top,bounds.right-bounds.left-controls_w,bounds.bottom-bounds.top);
        let hover = contains(select,self.hover.0,self.hover.1);
        let focused = self.focus == Some(self.hits.len());
        let fill = if active { 0x292929 } else if hover { 0x222222 } else { PANEL };
        let border = if focused || active { 0x777777 } else { LINE };
        c.shape(bounds,6,fill,border);
        let label = if launcher { "PeartoLauncher" } else { name.trim_end_matches(".log") };
        c.label(label,select.left+10,select.top,select.right-select.left-14,select.bottom-select.top,1,if active || hover { WHITE } else { MUTED });
        self.hits.push(Hit { bounds: select, action: Action::LogFile(if launcher {None} else {Some(name.to_owned())}) });
        let y = bounds.top+(bounds.bottom-bounds.top-control)/2;
        if !launcher {
            let copy = rect(bounds.right - control * 2 - gap * 2, y, control, control);
            self.log_copy_button(c, copy, name);
            let close = rect(bounds.right-control-gap,y,control,control);
            if self.closing_logs.iter().any(|item| item == name) {
                c.center("…",close,2,MUTED);
            } else {
                self.button(c,close,"×",Action::CloseLog(name.to_owned()),0);
            }
        }
    }

    fn logs(&mut self, c: &Canvas, left: i32, right: i32, h: i32) {
        use log_view::Level;
        self.page_title(c, left, right, "Logs");
        let top = 148;
        let bottom = h - 44;
        let source_w = log_view::source_width(right-left);
        let console_x = left + source_w + 12;
        let console_w = right - console_x;
        let row_h = 34;
        let row_gap = 4;
        box_field(c, rect(console_x, top, console_w, bottom-top));
        let mut files = self.log_files();
        // A live process/job must appear even before its first log write.
        for tab in &self.tabs {
            if tab.process.is_some() { files.push(format!("{}.log", tab.id)); }
            if tab.process.as_ref().is_some_and(|p| p.owns_router()) { files.push("atomic-router.log".into()); }
        }
        for job in &self.jobs {
            if !job.finished && let Some(i) = job.install { files.push(format!("{}-install.log", self.entries[i].id)); }
        }
        if let Some((log,_)) = &self.delegate_cancel { files.push((*log).into()); }
        if let Some(name) = &self.log_file { files.push(name.clone()); }
        files.retain(|name| name != "launcher.log" && !self.hidden_logs.contains(name));
        files.sort_by_key(|name| name.to_lowercase());
        files.dedup();
        let selected = self.log_file.clone().filter(|name| name != "launcher.log" && !self.hidden_logs.contains(name));
        let source_top = top+row_h+row_gap;
        let slots = ((bottom-source_top+row_gap)/(row_h+row_gap)).max(1) as usize;
        self.log_sources_max = files.len().saturating_sub(slots);
        self.log_sources_offset = self.log_sources_offset.min(self.log_sources_max);
        let source_content_w = source_w - if self.log_sources_max > 0 { 18 } else { 0 };
        self.log_source_row(c,rect(left,top,source_content_w,row_h),"launcher.log",selected.is_none());
        for (i,name) in files.iter().skip(self.log_sources_offset).take(slots).enumerate() {
            let bounds = rect(left,source_top+i as i32*(row_h+row_gap),source_content_w,row_h);
            self.log_source_row(c,bounds,name,selected.as_ref()==Some(name));
        }
        self.list_bar(c,list_scroll::Pane::LogSources,rect(left+source_w-14,source_top,14,bottom-source_top),files.len(),slots,self.log_sources_offset);
        let name = selected.as_deref().unwrap_or("launcher.log");
        let text_top = top+8;
        let text_h = (bottom-text_top-8).max(1);
        c.fill(rect(console_x+8,text_top,console_w-16,text_h),0x101010);
        let mut text = self.log_output(name);
        if selected.is_none() && text.is_empty() {
            text = self.activity.iter().rev().map(String::as_str).collect::<Vec<_>>().join("\n");
        }
        let visible = ((text_h-10)/19).max(1) as usize;
        // Reserve the scrollbar gutter even when the log is short to avoid reflow during live updates.
        let text_w = console_w-36-14;
        // Freeze only the selected text until copy, Escape or another click.
        // The underlying process continues writing its log during selection.
        if self.log_selection.as_ref().is_some_and(|s| s.source != name) { self.log_selection = None; }
        let text = if let Some(sel)=&self.log_selection {sel.text.clone()} else {log_view::normalize(&text)};
        let rows = log_view::layout(&text,((text_w-6)/9).max(1) as usize);
        self.log_visible = visible;
        self.log_output_max = rows.len().saturating_sub(visible);
        self.list_offset = self.list_offset.min(self.log_output_max);
        let range = log_view::range(rows.len(),visible,self.list_offset);
        let saved = c.clip(rect(console_x+8,text_top,console_w-16-14,text_h));
        if rows.is_empty() {
            c.label("Waiting for output…",console_x+18,text_top+8,text_w,28,1,MUTED);
        }
        let mut hit_rows = Vec::new();
        let text_x = console_x+18;
        let selection = self.log_selection.as_ref().map(|s| s.bounds());
        for (i,row) in rows[range].iter().enumerate() {
            let tint = match row.severity { Level::Error => 0xffad9e, Level::Warning => 0xe3c17b, Level::Info => WHITE };
            let y=text_top+5+i as i32*19;
            let edges=c.log_edges(row.text,row.start);
            if let Some(sel)=&selection {
                let a=sel.start.max(row.start);
                let b=sel.end.min(row.start+row.text.len());
                if a<b {
                    if let (Some(x0),Some(x1))=(edges.iter().find(|e|e.0==a),edges.iter().find(|e|e.0==b)) {
                        c.fill(rect(text_x+x0.1,y,(x1.1-x0.1).max(1),19),0x284c75);
                    }
                }
            }
            c.label(row.text,text_x,y,text_w,19,7,tint);
            hit_rows.push(log_view::HitRow{edges});
        }
        c.restore(saved);
        self.log_frame=Some(log_view::Frame{source:name.to_owned(),text:text.clone(),left:console_x+8,right:right-22,top:text_top,bottom:text_top+text_h,text_y:text_top+5,text_x,rows:hit_rows});
        self.list_bar(c, list_scroll::Pane::LogOutput, rect(right-17,text_top,14,text_h), rows.len(), visible, self.log_output_max-self.list_offset);
    }

    fn tab_screen(&mut self, c: &Canvas, left: i32, right: i32, h: i32, i: usize) {
        let (terminal, title, status, id) = {
            let t = &self.tabs[i];
            (t.terminal, t.title.clone(), t.status.clone(), t.id.clone())
        };
        if let Some(ready) = self.tabs[i].ocr_ready {
            self.header(c, left, right, &title, &status);
            let width = right - left;
            let active = self.ocr.task.is_some();
            if !active {
                self.button(c, rect(left, 157, 170.min(width), 34), "Choose PDF or image", Action::OcrPick, 0);
            }
            let filename = self.ocr.input.as_ref().and_then(|p| p.file_name())
                .map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            c.label(&filename, left, 200, width, 26, 2, WHITE);
            if active {
                self.button(c, rect(left, 238, 126.min(width), 34), "Cancel", Action::OcrCancel, 0);
            } else if ready && self.ocr.input.is_some() {
                self.button(c, rect(left, 238, 126.min(width), 34), "Convert", Action::OcrConvert, 1);
            }
            c.label(&self.ocr.status, left, 281, width, 26, 1, MUTED);
            if let Some(result) = &self.ocr.result {
                let markdown = result.markdown.clone();
                let json = result.json.clone();
                let folder = markdown.parent().map(Path::to_owned);
                let button_width = ((width - 20) / 3).clamp(1, 136);
                self.button(c, rect(left, 321, button_width, 34), "Open Markdown", Action::OpenFile(markdown), 0);
                self.button(c, rect(left + button_width + 10, 321, button_width, 34), "Open JSON", Action::OpenFile(json), 0);
                if let Some(folder) = folder {
                    self.button(c, rect(left + 2 * (button_width + 10), 321, button_width, 34), "Folder", Action::OpenFolder(folder), 0);
                }
            }
            return;
        }
        if self.tabs[i].embedded_terminal {
            // WebView2 owns the entire client area below the tab bar.
            // The native surface remains only as an error/loading placeholder.
            c.fill(rect(left,59,right-left,h-59),0x101010);
            c.label(&status,left+20,79,right-left-40,28,1,MUTED);
            return;
        }
        if terminal {
            c.label(&title, left, 79, right - left, 44, 4, WHITE);
            c.label(&status, left, 126, right - left, 25, 1, MUTED);
            let fit = ((h - 245) / 20).max(1) as usize;
            let output = read_tail(&self.root.join("Logs").join(format!("{id}.log")), 30_000);
            let lines: Vec<_> = output.lines().collect();
            box_field(c, rect(left, 164, right - left, h - 245));
            for (i, line) in lines
                .iter()
                .skip(lines.len().saturating_sub(fit))
                .enumerate()
            {
                c.label(
                    line,
                    left + 13,
                    171 + i as i32 * 20,
                    right - left - 26,
                    20,
                    1,
                    WHITE,
                );
            }
            box_field(c, rect(left, h - 66, right - left - 78, 32));
            self.button(
                c,
                rect(right - 69, h - 66, 69, 32),
                "Send",
                Action::Send,
                1,
            );
        } else {
            self.header(c, left, right, &title, &status);
        }
    }

    pub fn children(&mut self, w: i32, h: i32) {
        let left = self.sidebar_width(w) + 30;
        let right = w - 30;
        let dy = content_shift(self.has_top_bar());
        let h = h-dy;
        if self.settings_open() {
            self.settings_max = settings_max_scroll(h, !self.config_valid, self.chatgpt.is_some());
            self.settings_scroll = self.settings_scroll.clamp(0, self.settings_max);
            self.settings_height = (h - 44 - SETTINGS_TOP).max(1);
        }
        let search = self.selected.is_none()
            && self.view.is_none()
            && self.page == 0;
        unsafe {
            if search {
                let (x, y, sw) = catalog_view::toolbar_layout(right - left, catalog_view::FILTER_LABELS).search;
                MoveWindow(self.search, left + x + 38, y + 6 + dy, (sw - 49).max(1), 22, 1);
            }
            ShowWindow(self.search, if search { SW_SHOWNA } else { SW_HIDE });
            if search {
                let old = windows_sys::Win32::UI::Controls::EM_SETCUEBANNER;
                SendMessageW(
                    self.search,
                    old,
                    0,
                    wide("Search the catalog…").as_ptr() as isize,
                );
            }
            for (i, &widget) in self.fields.iter().enumerate() {
                let (x, y, width) = if self.selected.is_some() {
                    (left + 8, h - 58, right - left - 94)
                } else if matches!(self.view, Some(View::Edit(..))) {
                    (
                        left + 139,
                        222 + i as i32 * 43,
                        right - left - 147 - if i == 1 { 82 } else { 0 },
                    )
                } else {
                    (left + 139, 238 + i as i32 * 44, right - left - 147)
                };
                MoveWindow(widget, x, y + dy, width.max(1), 21, 1);
                ShowWindow(widget, SW_SHOWNA);
            }
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some(browser) = &tab.browser {
                workspace::browser_layout(
                    browser,
                    rect(self.sidebar_width(w), 59, w - self.sidebar_width(w), h + dy - 59),
                    self.selected == Some(i),
                    tab.embedded_terminal,
                );
            }
        }
    }
}

pub(crate) fn size(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.1} GiB", bytes as f64 / (1_u64 << 30) as f64)
    } else if bytes >= 1 << 20 {
        format!("{:.1} MiB", bytes as f64 / (1_u64 << 20) as f64)
    } else if bytes >= 1 << 10 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn rounded_disk_size(bytes: u64, minimum: bool) -> String {
    let prefix = if minimum { "≥" } else { "" };
    for (unit, divisor) in [("TB", 1_000_000_000_000), ("GB", 1_000_000_000), ("MB", 1_000_000), ("KB", 1_000)] {
        // Promote at rounding boundaries, so 999.9 MB becomes 1 GB.
        if bytes >= divisor - divisor / 2_000 {
            let value = if minimum { bytes / divisor } else { bytes.saturating_add(divisor / 2) / divisor };
            if value > 0 { return format!("{prefix}{value} {unit}"); }
        }
    }
    format!("{prefix}{bytes} B")
}

#[cfg(test)]
#[test]
fn download_space_uses_rounded_decimal_units() {
    assert_eq!(rounded_disk_size(14_526_258_464, false), "15 GB");
    assert_eq!(rounded_disk_size(103_421, false), "103 KB");
    assert_eq!(rounded_disk_size(999_900_000, false), "1 GB");
    assert_eq!(rounded_disk_size(1_999_900_000, true), "≥1 GB");
}

pub fn prepared_versions(root: &Path, id: &str) -> Vec<PathBuf> {
    let mut versions: Vec<_> = fs::read_dir(root.join("Apps").join(id).join("Versions"))
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    versions.sort();
    versions
}

#[cfg(test)]
mod shell_layout_tests {
    use super::*;
    #[test]
    fn application_tabs_keep_close_inside_without_overlapping_title() {
        for width in [64, 100, APP_TAB_WIDTH] {
            let (tab, title, close) = app_tab_bounds(212, width);
            assert!(title.left >= tab.left && title.right < close.left);
            assert!(close.right < tab.right && close.top > tab.top && close.bottom < tab.bottom);
            assert!(!contains(rect(tab.left, tab.top, close.left - tab.left, 32), close.left, close.top));
            assert!(contains(close, close.left, close.top));
        }
        for w in [640, 800, 1280, 1920, 3840] {
            for side in [0, sidebar(w)] {
                let x = side + 30 + 46;
                let available = w - 30 - x;
                let width = APP_TAB_WIDTH.min(available);
                let slots = (available + APP_TAB_GAP) / (width + APP_TAB_GAP);
                assert!(slots >= 1);
                assert!(x + slots * (width + APP_TAB_GAP) - APP_TAB_GAP <= w - 30);
            }
        }
    }
    #[test]
    fn settings_chatgpt_button_replaces_login_with_logout() {
        let (label, action, _) = settings_account_action(false, false);
        assert_eq!(label, "Connect");
        assert!(matches!(action, Action::ChatGptLogin));
        let (label, action, _) = settings_account_action(false, true);
        assert_eq!(label, "Disconnect");
        assert!(matches!(action, Action::ChatGptLogout));
        for connected in [false, true] {
            let (label, action, _) = settings_account_action(true, connected);
            assert_eq!(label, "Cancel");
            assert!(matches!(action, Action::ChatGptLogin));
        }
    }

    #[test]
    fn compact_settings_scroll_keeps_workspace_and_account_reachable() {
        assert_eq!(settings_account_top(false), 150);
        assert_eq!(settings_end(false,false), 608);
        assert_eq!(settings_end(true,false), 656);
        assert!(70 + 32 <= SETTINGS_ACCOUNT_HEIGHT);
        assert!(143 + 32 <= settings_account_height(true));
        assert_eq!(settings_end(false,true),674);
        for recovery in [false, true] {
            for connected in [false,true] {
                for h in [340, 400, 418, 466, 660, 719, 800, 1440, 2160] {
                    let max = settings_max_scroll(h, recovery, connected);
                    assert!(settings_end(recovery,connected) - max <= h - 44);
                    assert!(max >= 0);
                    assert_eq!(max == 0, settings_end(recovery,connected) <= h - 44);
                }
            }
        }
    }

    #[test]
    fn service_cards_adapt_and_fit_complete_rows() {
        for width in [400, 600, 760, 1038, 2200] {
            for height in [136, 290, 620] {
                let (columns, card, rows) = service_grid(width, height);
                assert_eq!(columns, if width >= 760 { 2 } else { 1 });
                assert!(columns as i32 * card + (columns as i32-1)*SERVICE_CARD_GAP <= width);
                assert!(rows as i32*SERVICE_CARD_HEIGHT+(rows as i32-1)*SERVICE_CARD_GAP <= height);
                assert!(card >= 176);
            }
        }
    }
    #[test]
    fn activity_scroll_reaches_services_after_downloads() {
        for cols in [1,2] { for jobs in [0,1,10,100] { for services in [0,1,9] {
            let (queue,cards,total) = activity_layout(jobs,services,cols,0);
            assert_eq!(total,queue+16+65+cards);
            for viewport in [300usize,600,1200] {
                let scroll = total.saturating_sub(viewport);
                assert!(total-scroll<=viewport);
                if jobs>0 { assert_eq!(queue,jobs*69-10); }
            }
        }}}
    }
    #[test]
    fn empty_shell_reclaims_header_and_keeps_modal_centered() {
        for h in [660,800,1440] {
            assert_eq!(content_shift(false),-59);
            assert_eq!(content_shift(true),0);
            for tabs in [false,true] {
                let r=visible_modal_bounds(212,1250,h,tabs);
                let top=if tabs {59}else{0};
                assert!(r.top>=top && r.bottom<=h);
                assert!((r.top+r.bottom-top-h).abs()<=1);
                assert_eq!(shifted_rect(rect(0,h-content_shift(tabs)-36,100,26),content_shift(tabs)).top,h-36);
            }
        }
    }
}
