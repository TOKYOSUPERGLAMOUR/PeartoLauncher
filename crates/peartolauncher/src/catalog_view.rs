//! Presentation-only catalog grouping and scrolling. Installer identities stay unchanged.
use peartolauncher::{Entry, Resource};

/// Known transfer bytes and the number of files without an expected size.
pub fn download_size<'a>(files: impl IntoIterator<Item = &'a Resource>) -> (u64, usize) {
    files.into_iter().fold((0u64, 0usize), |(bytes, unknown), f| {
        (bytes.saturating_add(f.bytes), unknown + if f.bytes == 0 { 1 } else { 0 })
    })
}

#[derive(Clone, Copy)]
pub enum CatalogWeight {
    Size(u64),
    Estimate(u64),
    Minimum(u64),
}

pub fn catalog_weight(entries: &[Entry], item: Item) -> Option<CatalogWeight> {
    let index = match item {
        Item::Entry(index) => index,
        Item::Pack(pack) => {
            let files = pack_files(entries, pack);
            let (bytes, unknown) = download_size(files.iter().map(|&(i, f)| &entries[i].files[f]));
            return weight_from_files(bytes, unknown);
        }
    };
    let entry = &entries[index];
    // Installed payload measured on Windows x64 for the current recipes.
    // Excludes shared runtimes, scratch space, cache and personal app state.
    // Mandatory model packs are included for the apps that install them.
    let measured = match entry.id.as_str() {
        "ai-toolkit-di-ostris" => 6_727_651_117,
        "atomic-agent" => 129_451_723,
        "bolt-diy" => 1_133_556_766,
        "browser-use" => 234_930_891,
        "clm" => 18_644_736_925,
        "comfyui-easy-install" => 8_080_819_320,
        "deepseek-harness" => 782_866_067,
        "flashvsr-v0-6" => 5_599_687_413,
        "kimodo" => 6_095_865_143,
        "llama-cpp-cuda-dflash2" => 1_407_955_089,
        "llm-wiki" => 135_343_508,
        "minicpm-ocr" => 3_447_864_213,
        "n8n" => 2_211_882_810,
        "pinokio" => 274_449_261,
        "qwen3-tts" => 3_753_805_691,
        "rea" => 328_151_677,
        "remotion" => 222_887_290,
        "security-audit-revisione-statica" => 944_073,
        "superpowers" => 1_305_927,
        "taste-skill" => 109_803_102,
        "transcribr" => 3_896_654_472,
        // These actions register an endpoint or CLI already on the PC.
        "artcraft-suite" | "unreal-mcp" => return Some(CatalogWeight::Size(0)),
        "blender-mcp" => return Some(CatalogWeight::Minimum(crate::installer::blender_mcp_source().bytes)),
        _ => {
            let (bytes, unknown) = download_size(&entry.files);
            return weight_from_files(bytes, unknown);
        }
    };
    Some(CatalogWeight::Estimate(measured))
}

fn weight_from_files(bytes: u64, unknown: usize) -> Option<CatalogWeight> {
    if bytes == 0 { return None; }
    Some(if unknown == 0 { CatalogWeight::Size(bytes) } else { CatalogWeight::Minimum(bytes) })
}

#[cfg(test)]
#[test]
fn every_visible_catalog_card_has_a_weight() {
    let entries = peartolauncher::catalog();
    for item in items(&entries, "Tutti", "", &[]) {
        assert!(catalog_weight(&entries, item).is_some(), "{item:?}");
    }
}


pub struct Pack {
    pub name: &'static str,
    pub description: &'static str,
    pub source: &'static str,
    pub members: &'static [&'static str],
}
pub const OCR_PACK_MEMBERS: &[&str] = &["minicpm-ocr-1-0-q8-0-gguf", "mmproj-model-f16-4x-gguf", "dspark-minicpm-ocr-1-0-q8-0-gguf"];
pub const PACKS: &[Pack] = &[
    Pack { name: "LFM 2.5", description: "Mixture-of-experts LLM", source: "https://huggingface.co/LiquidAI/LFM2.5-24B-A2B", members: &["lfm2-5-24b-a2b-q4-k-m-gguf"] },
    Pack { name: "Qwen3.8", description: "Dense LLM", source: "https://huggingface.co/Qwen/Qwen3.8-27B", members: &["qwen3-8-27b-gsq-rco-iq3-s-gguf", "qwen3-8-27b-uncensored-nomtp-q4-k-m-gguf", "qwen3-8-27b-dflash2-q4-k-m-gguf", "mmproj-qwen3-8-27b-q8-0-gguf", QWEN_TURBO, QWEN_TURBO_VISION] },
    Pack { name: "Inkling 2 Mini", description: "Looped mixture-of-experts LLM", source: "https://huggingface.co/thinkingmachines/Inkling-2-Mini", members: &["inkling-2-mini-iq4-nl-gguf", "mmproj-inkling-2-mini-q8-0-gguf"] },
    Pack { name: "MiniCPM-OCR · Pack", description: "Optical character recognition", source: "https://huggingface.co/openbmb/MiniCPM-OCR-1.0", members: OCR_PACK_MEMBERS },
];

pub fn is_model_entry(entry: &Entry) -> bool {
    matches!(entry.group.as_str(), "Modelli" | "ComfyUI" | "Pinokio")
}

pub fn card_source(entry: &Entry) -> &str {
    if is_model_entry(entry) && entry.source.starts_with("https://huggingface.co/") {
        entry.source.split_once("/blob/").map_or(&entry.source, |(repo, _)| repo)
    } else {
        &entry.source
    }
}

pub fn file_source(entry: &Entry, file: &Resource) -> String {
    if file.url.starts_with("https://huggingface.co/")
        && let Some((repo, version_and_file)) = file.url.split_once("/resolve/")
    {
        return format!("{repo}/blob/{version_and_file}");
    }
    entry.source.clone()
}
// Launch variants are explicit: projectors and drafts are never standalone LLMs.
#[derive(Clone, Copy, Debug)]
pub struct LlmVariant {
    pub model: &'static str,
    pub vision: Option<&'static str>,
    pub draft: Option<&'static str>,
}
impl LlmVariant {
    pub fn required(self) -> impl Iterator<Item = &'static str> {
        [Some(self.model), self.vision, self.draft].into_iter().flatten()
    }
}
const QWEN_GSQ: &str = "qwen3-8-27b-gsq-rco-iq3-s-gguf";
const QWEN_UC: &str = "qwen3-8-27b-uncensored-nomtp-q4-k-m-gguf";
const QWEN_VISION: &str = "mmproj-qwen3-8-27b-q8-0-gguf";
pub const QWEN_TURBO: &str = "qwen3-8-27b-davidau-turbo-mtp-q4-k-m-gguf";
const QWEN_TURBO_VISION: &str = "mmproj-qwen3-8-27b-davidau-turbo-f16-gguf";
const QWEN_DRAFT: &str = "qwen3-8-27b-dflash2-q4-k-m-gguf";
const INKLING: &str = "inkling-2-mini-iq4-nl-gguf";
const LFM: &[LlmVariant] = &[
    LlmVariant { model: "lfm2-5-24b-a2b-q4-k-m-gguf", vision: None, draft: None },
];
const QWEN: &[LlmVariant] = &[
    LlmVariant { model: QWEN_GSQ, vision: None, draft: None },
    LlmVariant { model: QWEN_GSQ, vision: Some(QWEN_VISION), draft: None },
    LlmVariant { model: QWEN_UC, vision: None, draft: Some(QWEN_DRAFT) },
    LlmVariant { model: QWEN_UC, vision: None, draft: None },
    LlmVariant { model: QWEN_UC, vision: Some(QWEN_VISION), draft: None },
    LlmVariant { model: QWEN_TURBO, vision: None, draft: None },
    LlmVariant { model: QWEN_TURBO, vision: Some(QWEN_TURBO_VISION), draft: None },
    LlmVariant { model: QWEN_TURBO, vision: None, draft: Some(QWEN_DRAFT) },
];
const INKLING_VARIANTS: &[LlmVariant] = &[
    LlmVariant { model: INKLING, vision: None, draft: None },
    LlmVariant { model: INKLING, vision: Some("mmproj-inkling-2-mini-q8-0-gguf"), draft: None },
];
// Agent prompts include system instructions and tool schemas; 4K/8K are too small.
pub const LLM_CONTEXTS: &[u32] = &[16384, 32768, 65536, 131072, 262144];
pub const LLM_DEFAULT_CONTEXT: u32 = 32768;
pub fn llm_variants(pack: usize) -> &'static [LlmVariant] {
    match pack { 0 => LFM, 1 => QWEN, 2 => INKLING_VARIANTS, _ => &[] }
}
pub fn llm_pack_for_model(id: &str) -> Option<usize> {
    (0..PACKS.len()).find(|&p| llm_variants(p).iter().any(|v| v.model == id))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Item { Entry(usize), Pack(usize) }

/// Short labels for the catalog cards; technical names remain in the manifest.
pub fn card_title(entry: &Entry) -> &str {
    match entry.id.as_str() {
        "qwen-image-2-1-pack" => "Qwen Image",
        "minimax-h3-easy" => "MiniMax",
        "pixal3d-trellis-2" => "TRELLIS",
        _ => &entry.name,
    }
}

pub fn members(entries: &[Entry], pack: usize) -> Vec<usize> {
    PACKS[pack].members.iter().filter_map(|id| entries.iter().position(|e| e.id == *id)).collect()
}

/// One-click pack installation uses every manifest member, as in PeartoLauncher.
/// Already present or queued files are excluded by the caller.
pub fn pack_files(entries: &[Entry], pack: usize) -> Vec<(usize, usize)> {
    members(entries, pack).into_iter().flat_map(|index| {
        (0..entries[index].files.len()).map(move |file| (index, file))
    }).collect()
}

// Technical resources stay in the manifest and keep their installer identities.
// The visible catalog follows the original PeartoLauncher application/pack structure.
const HIDDEN: &[&str] = &[
    "comfyui-portable", "minimax-h3-synctile",
    "annotators", "laya", "pp-doclayoutv3", "trellis-2-4b",
    "qwen3-tts-customvoice-0-6b", "transcribr-whisper-large-v3",
];
const PINOKIO_APPS: &[&str] = &["transcribr", "flashvsr-v0-6", "bolt-diy", "ai-toolkit-di-ostris", "qwen3-tts"];
pub const COMFY_RUNTIME: &str = "comfyui-easy-install";
pub const PINOKIO_RUNTIME: &str = "pinokio";

/// Runtime companion for an installable catalog resource. Pinokio-category
/// applications keep their existing private launch recipes.
pub fn required_runtime(entry: &Entry) -> Option<&'static str> {
    if entry.id == COMFY_RUNTIME || entry.id == PINOKIO_RUNTIME { return None; }
    if entry.group == "ComfyUI" || entry.id == "minimax-h3-synctile" {
        Some(COMFY_RUNTIME)
    } else if entry.group == "Pinokio" || PINOKIO_APPS.contains(&entry.id.as_str()) {
        Some(PINOKIO_RUNTIME)
    } else { None }
}

#[cfg(test)]
#[test]
fn automatic_runtime_dependencies_match_manifest() {
    let entries = peartolauncher::catalog();
    let dependency = |id: &str| required_runtime(entries.iter().find(|e| e.id == id).unwrap());
    for id in ["pixal3d-trellis-2", "qwen-image-2-1-pack", "minimax-h3-easy", "minimax-h3-synctile"] {
        assert_eq!(dependency(id), Some(COMFY_RUNTIME));
    }
    for id in PINOKIO_APPS.iter().copied().chain(["qwen3-tts-customvoice-0-6b", "transcribr-whisper-large-v3"]) {
        assert_eq!(dependency(id), Some(PINOKIO_RUNTIME));
    }
    for id in [COMFY_RUNTIME, PINOKIO_RUNTIME, "llama-cpp-cuda-dflash2", "kimodo", "taste-skill", "lfm2-5-24b-a2b-q4-k-m-gguf"] {
        assert_eq!(dependency(id), None);
    }
    for id in [COMFY_RUNTIME, PINOKIO_RUNTIME] {
        assert!(crate::installer::supported(id));
    }
}

pub fn related(entry: &str) -> &'static [&'static str] {
    match entry {
        "qwen3-tts" => &["qwen3-tts-customvoice-0-6b"],
        "transcribr" => &["transcribr-whisper-large-v3"],
        _ => &[],
    }
}
pub fn workflow_indexes(entry: &str) -> &'static [usize] {
    match entry {
        "minimax-h3-easy" => &[0, 2],
        "pixal3d-trellis-2" => &[1],
        "qwen-image-2-1-pack" => &[3, 4, 5],
        _ => &[],
    }
}
pub fn workflow_owner(index: usize) -> Option<&'static str> {
    ["minimax-h3-easy", "pixal3d-trellis-2", "qwen-image-2-1-pack"]
        .into_iter().find(|id| workflow_indexes(id).contains(&index))
}
pub const INSTALLED_FILTER: &str = "Installate";
pub const MCP_FILTER: &str = "MCP";

// Each label is displayed at the index of its internal filter in crate::FILTERS.
pub const FILTER_LABELS: &[&str] = &[
    "All", "Apps", "Models", "ComfyUI", "Pinokio", "MCP", "Skills", "Installed",
];

// Filter membership only. Keep each entry's group for installation and management.
const MCP_APPS: &[&str] = &["artcraft-suite", "blender-mcp", "unreal-mcp", "llm-wiki", "rea", "remotion",
    "n8n", COMFY_RUNTIME, "browser-use"];
pub fn is_mcp_app(entry: &Entry) -> bool {
    MCP_APPS.contains(&entry.id.as_str())
}

/// Global search resets category filters, but preserves the installed filter.
pub fn filter_for_query(current: usize, query: &str) -> usize {
    if query.trim().is_empty() || matches!(crate::FILTERS.get(current).copied(),Some(INSTALLED_FILTER)) {
        current
    } else { 0 }
}

pub fn items(entries: &[Entry], group: &str, query: &str, workflows: &[(&str, &str)]) -> Vec<Item> {
    let query = query.trim().to_lowercase();
    let all = group == "Tutti" || group == INSTALLED_FILTER || !query.is_empty();
    let matches = |e: &Entry| format!("{} {} {} {} {}", card_title(e), e.name, e.desc, e.group, e.id).to_lowercase().contains(&query);
    let mut result = Vec::new();
    let mut seen = [false; 4];
    for category in ["App", "Skill", "Modelli", "ComfyUI", "Pinokio"] {
        for (i,e) in entries.iter().enumerate().filter(|(_, e)| e.group == category) {
            if HIDDEN.contains(&e.id.as_str()) || crate::ocr::variant_file(&e.id) { continue; }
            let hosted = PINOKIO_APPS.contains(&e.id.as_str());
            let has_workflows = !workflow_indexes(&e.id).is_empty();
            let mcp = is_mcp_app(e);
            let in_category = group == category && !mcp && (category != "App" || !hosted);
            if !(all || in_category
                || (group == "Pinokio" && hosted)
                || (group == MCP_FILTER && mcp)
                || (group == "Workflow" && has_workflows)) { continue; }
            if let Some(p) = PACKS.iter().position(|p| p.members.contains(&e.id.as_str())) {
                if p == 3 || seen[p] { continue; } // OCR pack belongs to the OCR application.
                seen[p] = true;
                let pack = &PACKS[p];
                if format!("{} {}", pack.name, pack.description).to_lowercase().contains(&query)
                    || members(entries,p).iter().any(|&j| matches(&entries[j])) {
                    result.push(Item::Pack(p));
                }
            } else if matches(e) || related(&e.id).iter().any(|id| entries.iter().any(|entry| entry.id == *id && matches(entry)))
                || (e.id == "minicpm-ocr" && entries.iter().any(|file| crate::ocr::variant_file(&file.id) && matches(file)))
                || workflow_indexes(&e.id).iter().any(|&j| workflows.get(j).is_some_and(|(name,file)| format!("{name} {file} workflow").to_lowercase().contains(&query))) {
                result.push(Item::Entry(i));
            }
        }
    }
    result
}

/// Compact toolbar coordinates, relative to the catalog content area.
/// Painting and the native edit control use the same search rectangle.
pub struct Toolbar {
    pub filters: Vec<(i32, i32, i32)>,
    pub search: (i32, i32, i32),
    pub bottom: i32,
}
pub const TOOLBAR_TOP: i32 = 76;
pub const SEARCH_HEIGHT: i32 = 34;
pub fn toolbar_layout(available: i32, labels: &[&str]) -> Toolbar {
    let available = available.max(1);
    let widths: Vec<i32> = labels.iter().map(|label| 21 + 8 * label.len() as i32).collect();
    let filters_width = widths.iter().sum::<i32>() + 7 * (widths.len().saturating_sub(1) as i32);

    let base_search = (available * 30 / 100).clamp(220, 380).min(available);
    let inline = available >= base_search + 16 + filters_width;
    let search_width = if inline {
        base_search
    } else {
        (available * 42 / 100).clamp(220, 430).min(available)
    };

    let search_x = 0;
    let search_y = TOOLBAR_TOP;
    let mut filters = Vec::with_capacity(widths.len());
    let mut x = if inline { search_width + 16 } else { 0 };
    let mut y = if inline { TOOLBAR_TOP + 1 } else { TOOLBAR_TOP + 41 };

    for width in widths {
        let width = width.min(available);
        if !inline && x > 0 && x + width > available {
            x = 0;
            y += 40;
        }
        filters.push((x, y, width));
        x += width + 7;
    }

    let filters_bottom = filters.iter().map(|&(_, y, _)| y + 31).max().unwrap_or(search_y + SEARCH_HEIGHT);
    Toolbar {
        filters,
        search: (search_x, search_y, search_width),
        bottom: filters_bottom.max(search_y + SEARCH_HEIGHT),
    }
}

/// Use the native 1200×640 catalog artwork ratio at every window size.
/// Additional columns keep cards readable rather than stretching their covers.
/// Overlay controls share the same positions for every card and catalog zoom.
pub fn card_corner_layout(width:i32)->(i32,i32,i32,i32){
    (10,90.min((width-56).max(1)),(width-38).max(10),28)
}
#[cfg(test)]
#[test]
fn catalog_corner_controls_do_not_overlap(){
    for available in [300,500,650,1023,1650,2300,3600] {
        for zoom in (70..=160).step_by(10){
            let (_,width,height)=grid_layout_zoom(available,zoom);
            let (tx,tw,ux,uw)=card_corner_layout(width);
            assert!(tx+tw<=ux && ux+uw<=width-5);
            assert!(38<=height-CARD_BODY);
        }
    }
}
pub const CARD_GAP: i32 = 16;
pub const CARD_ICON: i32 = 66;
pub const CARD_BODY: i32 = 134;
pub const CARD_INFO_GAP: i32 = 9;
pub const CARD_TEXT_HEIGHT: i32 = 42;
pub const CARD_ACTION_BOTTOM: i32 = 34;
pub fn normalized_zoom(zoom: i32) -> i32 {
    if zoom == 0 { 100 } else { ((zoom.clamp(70, 160)+5)/10)*10 }
}
#[cfg(test)]
pub fn grid_layout(available: i32) -> (i32, i32, i32) { grid_layout_zoom(available, 100) }
pub fn grid_layout_zoom(available: i32, zoom: i32) -> (i32, i32, i32) {
    let available = available.max(1);
    let zoom = normalized_zoom(zoom);
    let target = (320 * zoom / 100).max(210);
    let columns = ((available + CARD_GAP + 140 * zoom / 100) / target).max(1);
    let width = (available - (columns - 1) * CARD_GAP) / columns;
    let cover_height = ((width - 10).max(1) * 8 + 7) / 15;
    (columns, width, cover_height + CARD_BODY)
}

/// The modal is centered in the workspace (not the whole monitor), and never
/// covers the top bar. Its body scrolls independently of the catalog.
pub fn modal_bounds(left: i32, right: i32, height: i32) -> (i32, i32, i32, i32) {
    let available = (right - left).max(1);
    let width = (available - 12).max(1).min(760);
    let area_height = (height - 59).max(1);
    let modal_height = (area_height - 40).max(1).min(760);
    (left + (available - width) / 2, 59 + (area_height - modal_height) / 2, width, modal_height)
}

// Fit the panel to its actual controls, using the same measured content
// extent for the scrollbar and the centered outer rectangle.
pub fn fitted_modal_bounds(left: i32, right: i32, height: i32, end: i32) -> (i32,i32,i32,i32) {
    let (x,_,width,max_height)=modal_bounds(left,right,height);
    let requested=end.saturating_sub(76).max(0).saturating_add(70);
    let mh=requested.max(136).min(max_height);
    (x,59+((height-59).max(1)-mh)/2,width,mh)
}

pub fn scroll_max(count: usize, columns: usize, card_h: i32, gap: i32, viewport: i32) -> i32 {
    if count == 0 { return 0; }
    let rows = count.div_ceil(columns.max(1)) as i32;
    (rows * (card_h + gap) - gap - viewport.max(1)).max(0)
}

pub fn detail_scroll_max(end: i32, viewport: i32) -> i32 {
    (end.saturating_sub(76).saturating_sub(viewport.max(1))).max(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn search_precedes_filters_without_overlap() {
        for width in [300, 516, 640, 1023, 2300, 3600] {
            let t = toolbar_layout(width, FILTER_LABELS);
            let (sx, sy, sw) = t.search;
            assert_eq!(sx, 0); assert!(sw > 0 && sw <= width);
            assert_eq!(t.filters.len(), crate::FILTERS.len());
            for &(x,y,w) in &t.filters {
                assert!(x >= 0 && x+w <= width && y+31 <= t.bottom);
                assert!(y >= sy+SEARCH_HEIGHT || x >= sx+sw);
            }
            if width >= 1023 { assert_eq!(t.filters[0].1, sy+1); }
        }
    }
    #[test]
    fn larger_catalog_icons_clear_text_and_action_buttons() {
        assert_eq!(CARD_ICON, 44 * 3 / 2);
        for available in [500, 640, 1023, 1800, 2300, 3600] {
            for zoom in [70, 100, 160] {
                let (_, width, height) = grid_layout_zoom(available, zoom);
                let cover = height - CARD_BODY;
                let info_y = 5 + cover + CARD_INFO_GAP;
                let text_x = 10 + CARD_ICON + 10;
                let button_top = height - CARD_ACTION_BOTTOM;
                assert!(width - text_x - 10 > 0);
                assert!(info_y + CARD_ICON + 8 <= button_top);
                assert!(CARD_TEXT_HEIGHT <= CARD_ICON);
                assert!(info_y + CARD_ICON + 4 < button_top);
            }
        }
    }
    #[test]
    fn grid_preserves_original_cover_ratio_at_fullscreen_sizes() {
        for available in [300, 500, 650, 1023, 1650, 2300, 3600] {
            let (columns, width, height) = grid_layout(available);
            assert!(columns >= 1 && width > 10);
            assert!(columns * width + (columns - 1) * CARD_GAP <= available);
            let cover = height - CARD_BODY;
            assert!((cover * 15 - (width - 10) * 8).abs() <= 7);
            assert!(width <= 450, "{available}: {width}");
        }
        assert_eq!(grid_layout(1023).0, 3);
        assert!(grid_layout(2300).0 > 3);
    }
    #[test]
    fn zoom_resizes_columns_and_preserves_aspect() {
        assert_eq!(normalized_zoom(0),100);
        assert_eq!(normalized_zoom(999),160);
        assert_eq!(normalized_zoom(-1),70);
        for available in [800,1023,1800,2300] {
            let (a,aw,_) = grid_layout_zoom(available,70);
            let (b,bw,_) = grid_layout_zoom(available,160);
            assert!(a>b && aw<bw);
            for zoom in [70,100,160] {
                let (n,w,h)=grid_layout_zoom(available,zoom);
                assert!(n*w+(n-1)*CARD_GAP<=available);
                assert!(((h-CARD_BODY)*15-(w-10)*8).abs()<=7);
            }
        }
    }
    #[test]
    fn modal_stays_centered_and_inside_workspace() {
        for (left, right, h) in [(94,610,620), (212,1250,800), (212,2530,1440)] {
            let (x,y,w,mh) = modal_bounds(left,right,h);
            assert!(x >= left && x+w <= right && y>=59 && y+mh<=h);
            assert!((2*x+w-left-right).abs()<=1);
            assert!((2*y+mh-59-h).abs()<=1);
        }
    }
    #[test]
    fn fitted_modal_has_no_unused_full_height_and_stays_centered() {
        for (left,right,h) in [(94,610,620),(212,1250,800),(212,2530,1440)] {
            let (_,_,_,cap)=modal_bounds(left,right,h);
            for end in [78,120,230,450,900,1800] {
                let (x,y,w,mh)=fitted_modal_bounds(left,right,h,end);
                assert!(x>=left && x+w<=right && y>=59 && y+mh<=h);
                assert!((2*y+mh-59-h).abs()<=1);
                assert!(w<=760 && mh<=cap);
                assert_eq!(mh,(end-76+70).max(136).min(cap));
            }
        }
    }
    #[test]
    fn detail_scroll_reaches_last_control_without_negative_offset() {
        assert_eq!(super::detail_scroll_max(660, 400), 184);
        assert_eq!(super::detail_scroll_max(510, 700), 0);
        assert_eq!(super::detail_scroll_max(1800, 300), 1424);
    }
    use super::*;
    #[test]
    fn original_catalog_apps_and_nested_packs() {
        let entries = peartolauncher::catalog();
        let all = items(&entries, "Tutti", "", crate::storage::WORKFLOWS);
        let visible: Vec<_> = all.iter().filter_map(|item| match *item { Item::Entry(i) => Some(entries[i].id.as_str()), _ => None }).collect();
        for id in HIDDEN { assert!(!visible.contains(id), "{id}"); }
        assert_eq!(all.iter().filter(|i| matches!(i, Item::Pack(_))).count(), 3);
        assert_eq!(items(&entries, "App", "", &[]).len(), 7);
        assert_eq!(items(&entries, "Pinokio", "", &[]).len(), 5);
        assert_eq!(related("qwen3-tts"), &["qwen3-tts-customvoice-0-6b"]);
        assert_eq!(related("transcribr"), &["transcribr-whisper-large-v3"]);
        assert_eq!(members(&entries, 3).len(), 3);
    }
    #[test]
    fn pinokio_cards_are_excluded_from_app_filter_only() {
        let entries = peartolauncher::catalog();
        let apps = items(&entries, "App", "", &[]);
        let pinokio = items(&entries, "Pinokio", "", &[]);
        let all = items(&entries, "Tutti", "", &[]);
        let installed = items(&entries, INSTALLED_FILTER, "", &[]);
        assert_eq!(pinokio.len(), PINOKIO_APPS.len());
        for id in PINOKIO_APPS {
            let i = entries.iter().position(|e| e.id.as_str() == *id).unwrap();
            let item = Item::Entry(i);
            assert!(!apps.contains(&item), "{id}");
            assert!(pinokio.contains(&item) && all.contains(&item) && installed.contains(&item), "{id}");
            assert_eq!(all.iter().filter(|&&candidate| candidate == item).count(), 1);
            assert_eq!(required_runtime(&entries[i]), Some(PINOKIO_RUNTIME));
            assert!(items(&entries, "Tutti", id, &[]).contains(&item));
        }
        assert!(apps.iter().all(|item| !pinokio.contains(item)));
        let runtime = Item::Entry(entries.iter().position(|e| e.id == PINOKIO_RUNTIME).unwrap());
        assert!(apps.contains(&runtime));
        assert!(!pinokio.contains(&runtime));
    }
    #[test]
    fn ocr_pack_is_complete_and_owned_by_application() {
        let entries = peartolauncher::catalog();
        let files = pack_files(&entries, 3);
        assert_eq!(files.len(), OCR_PACK_MEMBERS.len());
        assert_eq!(OCR_PACK_MEMBERS.len(), 3);
        for (i, f) in files {
            let file = &entries[i].files[f];
            assert!(file.name.ends_with(".gguf"));
            assert!(file.bytes > 0 && file.sha256.len() == 64);
        }
        let visible = items(&entries, "Tutti", "", &[]);
        assert!(!visible.contains(&Item::Pack(3)));
        assert!(visible.iter().any(|item| matches!(item, Item::Entry(i) if entries[*i].id == "minicpm-ocr")));
    }
    #[test]
    fn mcp_filter_keeps_its_cards_out_of_app_and_skill_filters() {
        let entries = peartolauncher::catalog();
        let filtered = items(&entries, MCP_FILTER, "", &[]);
        let apps = items(&entries, "App", "", &[]);
        let skills = items(&entries, "Skill", "", &[]);
        let all = items(&entries, "Tutti", "", &[]);
        assert_eq!(filtered.len(), MCP_APPS.len());
        for (id, title) in [
            ("artcraft-suite", "ArtCraft Suite"), ("blender-mcp", "Blender"),
            ("unreal-mcp", "Unreal Engine"), ("llm-wiki", "LLM Wiki"), ("rea", "REA"), ("remotion", "Remotion"),
            ("n8n", "n8n"), (COMFY_RUNTIME, "ComfyUI Easy Install"), ("browser-use", "Browser Use"),
        ] {
            let i = entries.iter().position(|e| e.id == id).unwrap();
            let item = Item::Entry(i);
            assert!(filtered.contains(&item) && !apps.contains(&item) && all.contains(&item));
            assert!(!skills.contains(&item));
            assert_eq!(card_title(&entries[i]), title);
            assert!(entries[i].desc.contains("MCP") || matches!(id, COMFY_RUNTIME | "browser-use"));
            assert!(entries[i].desc.chars().count() <= 40);
            assert!(items(&entries, "Tutti", "MCP", &[]).contains(&item));
            assert!(!items(&entries, "Modelli", "", &[]).contains(&item));
            assert!(!items(&entries, "Pinokio", "", &[]).contains(&item));
            assert!(!items(&entries, "ComfyUI", "", &[]).contains(&item));
        }
        assert_eq!(crate::FILTERS.iter().filter(|&&f| f == MCP_FILTER).count(), 1);
    }
    #[test]
    fn concise_catalog_copy_preserves_technical_identities() {
        let entries = peartolauncher::catalog();
        for (id, title, desc) in [
            ("qwen-image-2-1-pack", "Qwen Image", "Generate images."),
            ("minimax-h3-easy", "MiniMax", "Generate audio and video."),
            ("pixal3d-trellis-2", "TRELLIS", "Create 3D models."),
        ] {
            let i = entries.iter().position(|e| e.id == id).unwrap();
            assert_eq!(card_title(&entries[i]), title);
            assert_eq!(entries[i].desc, desc);
            assert!(items(&entries, "ComfyUI", title, &[]).contains(&Item::Entry(i)));
        }
        assert_eq!(PACKS[0].description, "Mixture-of-experts LLM");
        assert_eq!(PACKS[1].description, "Dense LLM");
        assert_eq!(PACKS[2].description, "Looped mixture-of-experts LLM");
        let skills: Vec<_> = entries.iter().filter(|e| e.group == "Skill").collect();
        assert_eq!(skills.len(), 4);
        for e in skills {
            assert!(e.desc.ends_with('.'));
            assert!(e.desc.chars().count() <= 40);
        }
    }
    #[test]
    fn comfy_launch_and_minimax_workflows_are_separate() {
        assert!(workflow_indexes(COMFY_RUNTIME).is_empty());
        assert_eq!(workflow_indexes("minimax-h3-easy"), &[0, 2]);
        assert_eq!(workflow_owner(2), Some("minimax-h3-easy"));
        assert!(related("minimax-h3-easy").is_empty());
    }
    #[test]
    fn comfyui_packs_include_all_manifest_resources() {
        let entries = peartolauncher::catalog();
        for (id, count) in [("pixal3d-trellis-2", 7), ("minimax-h3-easy", 5), ("qwen-image-2-1-pack", 7)] {
            let e = entries.iter().find(|e| e.id == id).unwrap();
            assert_eq!(e.group, "ComfyUI");
            assert_eq!(e.files.len(), count);
            assert!(e.files.iter().all(|f| !f.url.is_empty() && !f.name.is_empty()));
            assert!(!workflow_indexes(id).is_empty());
        }
    }
    #[test]
    fn one_click_gguf_packs_include_all_manifest_components() {
        let entries = peartolauncher::catalog();
        for (pack, count) in [(0, 1), (1, 6), (2, 2)] {
            let files = pack_files(&entries, pack);
            assert_eq!(files.len(), count);
            assert!(files.iter().all(|&(i, f)| entries[i].files[f].name.ends_with(".gguf")));
            let (bytes, unknown) = download_size(files.iter().map(|&(i,f)| &entries[i].files[f]));
            assert!(bytes > 0);
            assert_eq!(unknown, 0);
        }
    }
    #[test]
    fn system_prerequisites_stay_available_but_hidden_from_catalog() {
        let entries = peartolauncher::catalog();
        let technical: Vec<_> = entries.iter().filter(|e| e.group == "Prerequisiti").collect();
        assert_eq!(technical.len(), 10);
        let all = items(&entries, "Tutti", "", crate::storage::WORKFLOWS);
        assert_eq!(all.len(), 30);
        assert!(all.iter().all(|item| !matches!(item, Item::Entry(i) if entries[*i].id == crate::higgsfield::ID)));
        for item in all {
            if let Item::Entry(i) = item {
                assert_ne!(entries[i].group, "Prerequisiti");
            }
        }
        for e in technical {
            assert!(items(&entries, "Tutti", &e.id, crate::storage::WORKFLOWS)
                .iter().all(|item| !matches!(*item, Item::Entry(i) if entries[i].id == e.id)));
        }
        assert!(items(&entries, "Prerequisiti", "", crate::storage::WORKFLOWS).is_empty());
    }
    #[test]
    fn filters_find_workflows_by_pack_and_search_members() {
        let entries = peartolauncher::catalog();
        assert_eq!(items(&entries, "Modelli", "mmproj-qwen", &[]), vec![Item::Pack(1)]);
        assert_eq!(items(&entries, "App", "mmproj-qwen", &[]), vec![Item::Pack(1)]);
        let result = items(&entries, "Workflow", "", crate::storage::WORKFLOWS);
        assert_eq!(result.len(), 3);
        for i in 0..crate::storage::WORKFLOWS.len() { assert!(workflow_owner(i).is_some()); }
        let result = items(&entries, "Workflow", "Qwen Image — Edit", crate::storage::WORKFLOWS);
        assert_eq!(result.len(), 1);
        assert!(matches!(result[0], Item::Entry(i) if entries[i].id == "qwen-image-2-1-pack"));
    }
    #[test]
    fn typing_search_resets_filters_and_searches_all_visible_resources() {
        let entries = peartolauncher::catalog();
        for (i, group) in crate::FILTERS.iter().enumerate() {
            let expected = if matches!(*group, INSTALLED_FILTER) { i } else { 0 };
            assert_eq!(filter_for_query(i, "Qwen"), expected);
            assert_eq!(filter_for_query(i, "  "), i);
            for query in ["Atomic", "mmproj-qwen", "Qwen Image — Edit", "nonexistent-xyz"] {
                assert_eq!(items(&entries, group, query, crate::storage::WORKFLOWS),
                    items(&entries, "Tutti", query, crate::storage::WORKFLOWS));
            }
        }
        let filter = filter_for_query(5, "Atomic");
        assert_eq!(filter_for_query(filter, ""), 0);
        assert!(items(&entries, "Skill", "Atomic Agent", &[]).iter().any(|item|
            matches!(*item, Item::Entry(i) if entries[i].id == "atomic-agent")));
        assert_eq!(items(&entries, "Tutti", "", &[]).len(), 30);
    }
    #[test]
    fn installed_filter_searches_all_catalog_categories() {
        let entries = peartolauncher::catalog();
        assert_eq!(items(&entries, INSTALLED_FILTER, "", &[]), items(&entries, "Tutti", "", &[]));
        let index = crate::FILTERS.iter().position(|&f| f == INSTALLED_FILTER).unwrap();
        assert_eq!(filter_for_query(index, "Inkling"), index);
        assert_eq!(filter_for_query(index, ""), index);
        assert_eq!(items(&entries, INSTALLED_FILTER, "Inkling", &[]), vec![Item::Pack(2)]);
    }
    #[test]
    fn pinned_model_metadata_and_partial_sizes() {
        let entries = peartolauncher::catalog();
        for entry in entries.iter().filter(|e| matches!(e.group.as_str(), "Modelli" | "ComfyUI" | "Pinokio")) {
            for file in &entry.files {
                assert!(file.bytes > 0, "{}", file.name);
                assert_eq!(file.sha256.len(), 64, "{}", file.name);
                assert!(file.sha256.bytes().all(|b| b.is_ascii_hexdigit()));
            }
        }
        let lfm = entries.iter().find(|e| e.id == "lfm2-5-24b-a2b-q4-k-m-gguf").unwrap();
        assert_eq!(download_size(&lfm.files), (14_526_258_464, 0));
        let unknown = Resource { name: "unknown".into(), url: String::new(), sha256: String::new(), bytes: 0 };
        assert_eq!(download_size(lfm.files.iter().chain(std::iter::once(&unknown))), (14_526_258_464, 1));
        assert_eq!(download_size(std::iter::empty::<&Resource>()), (0, 0));
    }
    #[test]
    fn scrolling_reaches_last_row_even_after_resize() {
        assert_eq!(scroll_max(0,3,230,16,430),0);
        assert_eq!(scroll_max(2,3,230,16,430),0);
        assert_eq!(scroll_max(7,3,230,16,430),292);
        assert_eq!(scroll_max(7,2,230,16,430),538);
    }
}

#[cfg(test)]
#[test]
fn llm_presets_resolve_catalog_resources() {
    let entries = peartolauncher::catalog();
    for (pack, group) in PACKS.iter().enumerate().take(3) {
        assert!(!llm_variants(pack).is_empty());
        for variant in llm_variants(pack) {
            assert_eq!(llm_pack_for_model(variant.model), Some(pack));
            for id in variant.required() {
                assert!(group.members.contains(&id));
                assert!(entries.iter().any(|e| e.id == id && !e.files.is_empty()));
            }
            if let Some(draft) = variant.draft {
                assert_eq!(draft, QWEN_DRAFT);
                assert!(matches!(variant.model, QWEN_UC | QWEN_TURBO));
            }
        }
    }
    assert!(llm_variants(3).is_empty());
    assert!(LLM_CONTEXTS.contains(&LLM_DEFAULT_CONTEXT));
}

#[cfg(test)]
#[test]
fn model_sources_distinguish_model_cards_from_file_pages() {
    let entries = peartolauncher::catalog();
    let turbo = entries.iter().find(|e| e.id == QWEN_TURBO).unwrap();
    assert_eq!(PACKS[1].source, "https://huggingface.co/Qwen/Qwen3.8-27B");
    assert_eq!(file_source(turbo, &turbo.files[0]), turbo.source);
    for entry in entries.iter().filter(|entry| is_model_entry(entry)) {
        let source = card_source(entry);
        assert!(peartolauncher::web_url(source).is_some() && !source.contains("/blob/"));
        for file in &entry.files {
            let source = file_source(entry, file);
            assert!(source.contains("/blob/") && !source.contains("/resolve/"));
        }
    }
}
