#![cfg_attr(not(test), windows_subsystem = "windows")]

mod artwork;
mod catalog_view;
mod catalog_status;
mod atomic_router;
mod bolt_bridge;
mod clm_runtime;
mod chatgpt;
mod chatgpt_protocol;
mod chatgpt_usage;
mod cloud_agents;
mod draw;
mod dsh_web;
mod installer;
mod job_queue;
mod legacy;
mod log_view;
mod list_scroll;
mod mcp;
mod node_runtime;
mod external_mcp;
mod higgsfield;
mod kimodo_access;
mod ocr;
mod remotion_mcp;
mod additional_mcp;
mod models;
mod monitor;
mod storage;
mod skills;
mod short_paths;
mod terminal;
mod terminal_web;
mod ui;
mod workspace;
mod workflow;
mod wiki_models;
mod updates;

use peartolauncher::{Config, Entry, Profile, catalog, web_url};
use draw::*;
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    time::{Duration, Instant},
};
use storage::{Download, Event};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{Com::*, LibraryLoader::GetModuleHandleW},
    UI::{
        Controls::Dialogs::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::ShellExecuteW,
        WindowsAndMessaging::*,
    },
};
use workspace::{Browser, Process, wide};

const TITLE: &str = "PeartoLauncher";
const SEARCH: u16 = 10;
const FIRST_FIELD: u16 = 30;
const PAGES: &[&str] = &["Catalog", "Activity", "Logs", "Account"];
const FILTERS: &[&str] = &[
    "Tutti",
    "App",
    "Modelli",
    "ComfyUI",
    "Pinokio",
    catalog_view::MCP_FILTER,
    "Skill",
    catalog_view::INSTALLED_FILTER,
];
const DOWNLOAD_SHORTCUT: u16 = b'2' as u16;
const LOG_SHORTCUT: u16 = b'J' as u16;
const WEBVIEW_SHORTCUT: u32 = WM_APP + 1;
const WEBVIEW_PERMISSION: u32 = WM_APP + 2;
const WEBVIEW_TERMINAL_FOCUS: u32 = WM_APP + 3;
const FULLSCREEN_SHORTCUT: usize = 11;
const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:8080";

#[derive(Clone)]
enum Action {
    Page(usize),
    Filter(usize),
    Select(usize),
    CatalogScroll(i32),
    CatalogZoom(i32),
    SettingsScroll(i32),
    DetailScroll(i32),
    CatalogPack(usize),
    Search,
    Home,
    ToggleSidebar,
    Source(usize),
    PackSource(usize),
    FileSource(usize, usize),
    Queue(usize, Option<usize>),
    QueuePack(usize),
    Install(usize),
    Uninstall(usize),
    CatalogUninstall(catalog_view::Item),
    CatalogMcp(usize),
    LlmContext(usize, u32),
    OpenFolder(PathBuf),
    SaveProfile,
    BrowseProgram,
    Restore,
    Backup,
    ApplyRestore,
    Launch(usize),
    LaunchComfy(usize, installer::ComfyMode, Option<usize>),
    LaunchWorkflow(usize),
    CloseTab(usize),
    Tab(usize),
    Stop(usize),
    Prepare(usize, usize),
    ChooseVersion(usize, PathBuf),
    Cancel(usize),
    Retry(usize),
    OpenFile(PathBuf),
    OcrPick,
    OcrConvert,
    OcrCancel,
    OcrModel,
    OcrAcceleration,
    LogFile(Option<String>),
    CloseLog(String),
    CopyLog(String),
    OpenLauncherArtwork,
    SetupArtcraft(usize),
    LogSources(i32),
    Import,
    Send,
    ImportNexus,
    ListScroll(i32),
    LinkAgent(u8),
    HiggsfieldConnect,
    HiggsfieldDisconnect,
    McpImport,
    McpAddUnreal,
    McpCli(bool),
    McpBlenderUv,
    McpBlenderAuto,
    McpDetectArtcraft,
    McpDocs(u8),
    McpToggle(String),
    McpRemove(String),
    McpCheck(String),
    McpN8nToken,
    CheckUpdates,
    ChatGptLogin,
    ChatGptLogout,
    AccountUsage(&'static str),
    ChatGptSettings,
    ChatGptDefault,
    CloudAgent(cloud_agents::Agent, cloud_agents::Operation),
    DshHybrid(u8),
    AtomicFusion(u8),
    ToggleAtomicRouter,
    SkillToggle(skills::Skill, bool),
    SkillUpdate(skills::Skill),
}
#[derive(Clone, Copy)]
struct ListBar {
    pane: list_scroll::Pane,
    track: RECT,
    thumb: RECT,
    max: usize,
}

struct Hit {
    bounds: RECT,
    action: Action,
}

struct Job {
    request: Download,
    install: Option<usize>,
    skill: Option<skills::Skill>,
    phase: String,
    received: u64,
    total: Option<u64>,
    rx: Option<Receiver<Event>>,
    installer_downloads: Vec<PathBuf>,
    finished: bool,
    failed: bool,
}


fn job_kind(job: &Job, entries: &[Entry]) -> job_queue::Kind {
    if job.skill.is_some() { return job_queue::Kind::Exclusive; }
    if let Some(i) = job.install { return job_queue::installer_kind(&entries[i].id); }
    // Raw application archives may also be downloaded by an installer. Model
    // files are safe in parallel except with exclusive shared-resource recipes.
    if job.request.path.starts_with(job.request.root.join("Models")) {
        job_queue::Kind::File
    } else {
        job_queue::Kind::Exclusive
    }
}

// Keep the original job indices stable for pending work and button actions.
// Keep active work visible; for each idle resource the
// latest terminal attempt decides whether a failure still needs attention.
// A successful attempt must shadow older failures even though it is invisible.
fn visible_download_jobs(jobs: &[Job]) -> Vec<usize> {
    let key = |i: usize| (jobs[i].install, jobs[i].request.path.as_path());
    let mut seen = std::collections::HashSet::new();
    let mut visible = Vec::new();
    for (i, job) in jobs.iter().enumerate().rev() {
        if !job.finished {
            seen.insert(key(i));
            visible.push(i);
        }
    }
    for (i, job) in jobs.iter().enumerate().rev() {
        if job.finished && seen.insert(key(i)) && job.failed {
            visible.push(i);
        }
    }
    visible.sort_unstable_by(|a, b| b.cmp(a));
    visible
}

// Do not hide failed installs or hide the log while a retry is pending.
fn completed_install_log(jobs: &[Job], job_index: usize) -> Option<usize> {
    let job = jobs.get(job_index)?;
    let index = job.install?;
    (job.finished && !job.failed && !jobs.iter().any(|other|
        !other.finished && other.install == Some(index))).then_some(index)
}

#[cfg(test)]
mod download_queue_tests {
    use super::*;

    fn job(finished: bool, failed: bool) -> Job {
        Job {
            request: Download {
                label: "Test".into(), root: PathBuf::new(), path: PathBuf::new(),
                url: String::new(), sha256: String::new(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
            install: None, skill: None, phase: String::new(), received: 100, total: Some(100),
            rx: None, installer_downloads: Vec::new(), finished, failed,
        }
    }

    #[test]
    fn only_successful_install_log_closes_after_activation() {
        let mut jobs = vec![job(true, false), job(true, true), job(false, false), job(true, false)];
        jobs[0].install = Some(1);
        jobs[1].install = Some(2);
        jobs[2].install = Some(1);
        assert_eq!(completed_install_log(&jobs, 0), None); // retry still running
        assert_eq!(completed_install_log(&jobs, 1), None); // failed
        assert_eq!(completed_install_log(&jobs, 2), None); // active
        assert_eq!(completed_install_log(&jobs, 3), None); // only a download
        jobs[2].finished = true;
        assert_eq!(completed_install_log(&jobs, 2), Some(1));
        jobs[2].failed = true; // registration failed
        assert_eq!(completed_install_log(&jobs, 2), None);
    }

    #[test]
    fn completed_downloads_disappear_without_changing_pending_or_failed_indices() {
        let mut jobs = vec![job(false, false), job(true, false), job(true, true), job(false, false)];
        for (i, job) in jobs.iter_mut().enumerate() {
            job.request.path = PathBuf::from(format!("resource-{i}"));
        }
        jobs[0].phase = "Verifica".into(); // 100% transferred is not yet complete.
        assert_eq!(visible_download_jobs(&jobs), vec![3, 2, 0]);
        jobs[3].finished = true;
        assert_eq!(visible_download_jobs(&jobs), vec![2, 0]);
        // Retry an unsuccessful job, then finish both remaining operations.
        jobs[2].finished = false;
        jobs[2].failed = false;
        assert_eq!(visible_download_jobs(&jobs), vec![2, 0]);
        jobs[0].finished = true;
        jobs[2].finished = true;
        assert!(visible_download_jobs(&jobs).is_empty());
    }

    #[test]
    fn later_installation_supersedes_previous_failure() {
        let mut jobs = vec![job(true, true), job(true, true), job(false, false)];
        for j in &mut jobs { j.install = Some(7); }
        jobs[2].phase = "Verifica".into();
        assert_eq!(visible_download_jobs(&jobs), vec![2]);
        jobs[2].finished = true;
        assert!(visible_download_jobs(&jobs).is_empty());
        jobs[2].failed = true; // e.g. registration failed: still actionable
        assert_eq!(visible_download_jobs(&jobs), vec![2]);
    }

    #[test]
    fn separate_model_files_and_installers_do_not_shadow_each_other() {
        let mut jobs = vec![job(true, true), job(true, true), job(true, false), job(false, false)];
        jobs[0].request.path = PathBuf::from("a.gguf");
        jobs[1].request.path = PathBuf::from("b.gguf");
        jobs[2].request.path = PathBuf::from("a.gguf");
        jobs[3].request.path = PathBuf::from("a.gguf");
        jobs[3].install = Some(1);
        assert_eq!(visible_download_jobs(&jobs), vec![3, 1]);
    }

    #[test]
    fn active_retry_takes_priority_over_newer_terminal_attempt() {
        let mut jobs = vec![job(false, false), job(true, true)];
        for j in &mut jobs { j.install = Some(5); }
        assert_eq!(visible_download_jobs(&jobs), vec![0]);
    }
}

struct PendingWorkflow {
    index: usize,
    deadline: Instant,
    next_try: Instant,
    result: Option<Receiver<Result<bool, String>>>,
}
impl PendingWorkflow {
    fn new(index: usize) -> Self {
        Self { index, deadline: Instant::now()+Duration::from_secs(240), next_try: Instant::now(), result: None }
    }
}

struct Tab {
    id: String,
    title: String,
    endpoint: String,
    health: Option<Receiver<Result<bool, String>>>,
    health_url: Option<String>,
    next_probe: Instant,
    browser: Option<Browser>,
    ocr_ready: Option<bool>,
    pending_workflow: Option<PendingWorkflow>,
    bolt_bridge: Option<bolt_bridge::Bridge>,
    dsh_deadline: Option<Instant>,
    process: Option<Process>,
    terminal: bool,
    embedded_terminal: bool,
    status: String,
    last_cpu: Option<u64>,
    cpu_load: Option<f32>,
    ram: Option<u64>,
}

enum View {
    Detail(usize),
    Edit(Option<usize>, Option<String>),
    Restore(PathBuf, Config),
    CatalogPack(usize),
    ComfyLaunch(usize, Option<usize>),
}


enum CloseRequest {
    Ready,
    AlreadyScheduled,
    CanceledLogin,
    ConfirmInterrupt,
    ConfirmAfterOperation,
}

struct ComfyMcpSetup {
    rx: Receiver<Result<Vec<PathBuf>, String>>,
    cancel: Arc<AtomicBool>,
    enable: bool,
}

struct App {
    hwnd: HWND,
    search: HWND,
    fields: Vec<HWND>,
    field_font: HFONT,
    field_brush: HBRUSH,
    root: PathBuf,
    config: Config,
    config_valid: bool,
    _lock: Option<File>,
    entries: Vec<Entry>,
    model_files: Vec<models::ModelFile>,
    model_rx: Option<Receiver<std::io::Result<Vec<models::ModelFile>>>>,
    model_scanned: bool,
    skill_rx: Option<Receiver<Result<String, String>>>,
    chatgpt: Option<chatgpt::Service>,
    chatgpt_rx: Option<Receiver<Result<chatgpt::Service,String>>>,
    cloud_agent_sessions: [Option<(std::process::Child, cloud_agents::Operation)>; cloud_agents::AGENTS.len()],
    cloud_agent_installs: [Option<Receiver<Result<PathBuf, String>>>; cloud_agents::AGENTS.len()],
    higgsfield_login: Option<(Receiver<Result<(), String>>, Arc<AtomicBool>)>,
    chatgpt_cancel: Option<Arc<AtomicBool>>,
    workflow_requirements: Vec<String>,
    workflow_error: Option<String>,
    page: usize,
    sidebar_hidden: bool,
    filter: usize,
    query: String,
    offset: i32,
    catalog_max: i32,
    catalog_height: i32,
    catalog_wheel: i32,
    settings_scroll: i32,
    settings_max: i32,
    settings_height: i32,
    catalog_bar: Option<(RECT, RECT)>,
    catalog_drag: Option<i32>,
    detail_scroll: i32,
    detail_max: i32,
    detail_height: i32,
    detail_bounds: Option<RECT>,
    list_offset: usize,
    activity_max: usize,
    activity_visible: usize,
    list_bars: Vec<ListBar>,
    list_drag: Option<(list_scroll::Pane, i32)>,
    view: Option<View>,
    jobs: Vec<Job>,
    close_after_operation: bool,
    pending: VecDeque<usize>,
    activity: VecDeque<String>,
    log_file: Option<String>,
    hidden_logs: Vec<String>,
    closing_logs: Vec<String>,
    delegate_cancel: Option<(&'static str, Arc<AtomicBool>)>,
    log_sources_offset: usize,
    log_sources_max: usize,
    log_output_max: usize,
    log_visible: usize,
    log_selection: Option<log_view::Selection>,
    log_frame: Option<log_view::Frame>,
    tabs: Vec<Tab>,
    selected: Option<usize>,
    hover: (i32, i32),
    focus: Option<usize>,
    hits: Vec<Hit>,
    message: String,
    check: Option<Receiver<std::result::Result<String, String>>>,
    blender_setup: Option<Receiver<std::result::Result<(peartolauncher::ExternalMcp, Vec<PathBuf>), String>>>,
    comfy_mcp_setup: Option<ComfyMcpSetup>,
    kimodo_access: Option<kimodo_access::Task>,
    ocr: ocr::Panel,
    preparing: Option<(usize, Receiver<(PathBuf, std::result::Result<PathBuf, String>)>)>,
    download_cleanup: Option<Vec<PathBuf>>,
    nvidia: Option<Receiver<monitor::GpuStatus>>,
    gpu: Option<monitor::GpuStatus>,
    last_gpu: Instant,
    cpu: Option<(u64, u64)>,
    cpu_load: Option<f32>,
    last_cpu: Instant,
}

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

impl App {
    fn new(hwnd: HWND) -> Self {
        let root = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_owned))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Data");
        let (mut message, mut lock) = (String::new(), None);
        let mut config = Config {
            endpoint: DEFAULT_ENDPOINT.into(),
            ..Config::default()
        };
        let mut config_valid = true;
        use std::os::windows::fs::OpenOptionsExt;
        match storage::setup(&root).and_then(|_| {
            OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .share_mode(0)
                .open(root.join("Config/workspace.lock"))
        }) {
            Ok(file) => {
                lock = Some(file);
                if let Err(error) = storage::migrate_comfy_outputs(&root) {
                    message = format!("ComfyUI output migration: {error}");
                }
                if let Err(error) = storage::seed_workflows(&root) {
                    message = format!("Could not prepare workflows: {error}");
                }
                if let Err(error) = storage::seed_artwork(&root) {
                    message = format!("Could not prepare cover art: {error}");
                }
            }
            Err(error) => message = format!("Workspace unavailable: {error}"),
        }
        if lock.is_some() {
            if let Err(error) = skills::migrate_targets(&root) {
                message = format!("Shared skill migration: {error}");
            }
        }
        let config_path = root.join("Config/settings.json");
        if config_path.exists() {
            match storage::read_config(&config_path) {
                Ok(saved) => config = saved,
                Err(error) => {
                    message =
                        format!("Could not read the configuration. Restore a backup: {error}");
                    config_valid = false;
                }
            }
        }
        if lock.is_some() && config_valid {
            let mut migrated = config.clone();
            match installer::migrate_shared_node_profiles(&root, &mut migrated) {
                Ok(true) => match storage::write_config(&config_path, &migrated) {
                    Ok(()) => config = migrated,
                    Err(error) => message = format!("Could not save migrated Node profiles: {error}"),
                },
                Ok(false) => {},
                Err(error) => message = format!("Shared Node runtime migration failed: {error}"),
            }
            if let Some(profile) = config.profiles.get_mut(catalog_view::COMFY_RUNTIME) {
                match installer::migrate_comfy_runtime(&root, profile) {
                    Ok(true) => {
                        if let Err(error) = storage::write_config(&config_path, &config) {
                            message = format!("Could not save the migrated ComfyUI profile: {error}");
                        }
                    }
                    Ok(false) => {}
                    Err(error) => message = format!("ComfyUI runtime migration: {error}"),
                }
            }
        }
        if message.is_empty()
            && let Err(error) = workspace::webview_version()
        {
            message = error;
        }
        let search = unsafe { make_field(hwnd, SEARCH, false) };
        let field_font = unsafe {
            CreateFontW(
                -15,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                CLEARTYPE_QUALITY as u32,
                0,
                wide("Segoe UI").as_ptr(),
            )
        };
        unsafe {
            SendMessageW(search, WM_SETFONT, field_font as usize, 0);
        }
        let field_brush = unsafe { CreateSolidBrush(color(PANEL)) };
        let activity = read_tail(&root.join("Logs/launcher.log"), 24_000)
            .lines()
            .rev()
            .take(200)
            .map(str::to_owned)
            .collect();
        let chatgpt = if lock.is_some() { match chatgpt::Service::restore(&root) { Ok(s)=>s, Err(e)=>{if message.is_empty(){message=e;} None} } } else {None};
        let download_cleanup = (lock.is_some() && config_valid)
            .then(|| installer::legacy_completed_downloads(&root, config.external_mcp.get("blender")));
        Self {
            hwnd,
            search,
            fields: vec![],
            field_font,
            field_brush,
            root,
            config,
            config_valid,
            _lock: lock,
            entries: catalog(),
            model_files: Vec::new(),
            model_rx: None,
            model_scanned: false,
            skill_rx: None,
            chatgpt, chatgpt_rx:None, chatgpt_cancel:None,
            cloud_agent_sessions: std::array::from_fn(|_| None),
            cloud_agent_installs: std::array::from_fn(|_| None),
            higgsfield_login: None,
            workflow_requirements: Vec::new(),
            workflow_error: None,
            page: 0,
            sidebar_hidden: false,
            filter: 0,
            query: String::new(),
            offset: 0,
            catalog_max: 0,
            catalog_height: 1,
            catalog_wheel: 0,
            settings_scroll: 0,
            settings_max: 0,
            settings_height: 1,
            catalog_bar: None,
            catalog_drag: None,
            detail_scroll: 0,
            detail_max: 0,
            detail_height: 1,
            detail_bounds: None,
            list_offset: 0,
            activity_max: 0,
            activity_visible: 1,
            list_bars: Vec::new(),
            list_drag: None,
            view: None,
            jobs: vec![],
            close_after_operation: false,
            pending: VecDeque::new(),
            activity,
            log_file: None,
            hidden_logs: Vec::new(),
            closing_logs: Vec::new(),
            delegate_cancel: None,
            log_sources_offset: 0,
            log_sources_max: 0,
            log_output_max: 0,
            log_visible: 1,
            log_selection: None,
            log_frame: None,
            tabs: vec![],
            selected: None,
            hover: (-1, -1),
            focus: None,
            hits: vec![],
            message,
            check: None,
            blender_setup: None,
            comfy_mcp_setup: None,
            kimodo_access: None,
            ocr: ocr::Panel::default(),
            preparing: None,
            download_cleanup,
            nvidia: Some(monitor::gpu()),
            gpu: None,
            last_gpu: Instant::now(),
            cpu: monitor::cpu(),
            cpu_load: None,
            last_cpu: Instant::now(),
        }
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.message = msg.into();
    }
    fn log_files(&self) -> Vec<String> {
        use std::os::windows::fs::MetadataExt;
        let dir = self.root.join("Logs");
        let mut files: Vec<_> = fs::read_dir(dir).into_iter().flatten().filter_map(|item| {
            let item = item.ok()?;
            let name = item.file_name().into_string().ok()?;
            let meta = fs::symlink_metadata(item.path()).ok()?;
            if name.ends_with(".log") && meta.is_file() && meta.file_attributes() & 0x400 == 0 {
                if let Some(id) = log_view::archived_install_id(&name)
                    && self.log_path(&format!("{id}-install.log")).is_ok()
                {
                    return None;
                }
                let active = self.live_log_job(&name).is_some()
                    || (name == "blender-mcp-install.log" && self.blender_setup.is_some())
                    || (name == "comfy-mcp-install.log" && self.comfy_mcp_setup.is_some())
                    || (name == "minicpm-ocr-install.log" && self.ocr.task.is_some());
                if !active && log_view::is_install_log(&name)
                    && log_view::installation_succeeded(&read_tail(&item.path(), 8192))
                {
                    return None;
                }
                Some((meta.modified().ok(), name))
            } else { None }
        }).collect();
        files.sort_by(|a,b| b.cmp(a));
        files.into_iter().map(|(_,name)| name).collect()
    }

    fn show_log(&mut self, name: &str) {
        self.hidden_logs.retain(|item| item != name);
        self.closing_logs.retain(|item| item != name);
    }

    fn hide_log(&mut self, name: &str) {
        if name == "launcher.log" { return; }
        if !self.hidden_logs.iter().any(|item| item == name) {
            self.hidden_logs.push(name.to_owned());
        }
        if self.log_file.as_deref() == Some(name) {
            self.log_file = None;
            self.log_selection = None;
            self.list_offset = 0;
        }
        self.focus = None;
    }

    fn live_log_job(&self, name: &str) -> Option<usize> {
        self.jobs.iter().position(|job| !job.finished && job.install.is_some_and(|i|
            log_view::install_log_matches(name, &self.entries[i].id)))
    }

    fn close_log(&mut self, name: &str) {
        if name == "launcher.log" || self.closing_logs.iter().any(|item| item == name) { return; }
        // A shared router log controls all its owners; normal agent logs close only that agent.
        if name == "atomic-router.log" && self.router_in_use() {
            let owners: Vec<_> = self.tabs.iter().enumerate().filter(|(_, t)| t.process.as_ref().is_some_and(|p| p.owns_router())).map(|(i, _)| i).collect();
            for i in owners.into_iter().rev() {
                self.stop(i);
            }
            if !self.router_in_use() { self.hide_log(name); }
            return;
        }
        // Stop only a process owned by this launcher, never one found by name/PID.
        if let Some(i) = self.tabs.iter().position(|tab| log_view::process_log_matches(
            name, &tab.id, tab.process.as_ref().is_some_and(|p| p.owns_router()))) {
            // stop() also hides the process logs, but only after successful termination.
            self.stop(i);
            return;
        }
        if let Some(i) = self.live_log_job(name) {
            self.act(Action::Cancel(i));
            if !self.jobs[i].finished {
                self.closing_logs.push(name.to_owned());
                return;
            }
        }
        if let Some((log,cancel)) = &self.delegate_cancel {
            if name == *log {
                cancel.store(true, Ordering::Relaxed);
                self.closing_logs.push(name.to_owned());
                return;
            }
        }
        self.hide_log(name);
    }

    fn log_path(&self, name: &str) -> std::io::Result<PathBuf> {
        use std::os::windows::fs::MetadataExt;
        let path = Path::new(name);
        if path.components().count() != 1 || !name.ends_with(".log")
            || peartolauncher::safe_relative(name).is_none() {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid log name"));
        }
        let path = self.root.join("Logs").join(path);
        let meta = fs::symlink_metadata(&path)?;
        if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "Invalid log file"));
        }
        Ok(path)
    }

    fn log_output(&self, name: &str) -> String {
        self.log_path(name).map(|path| read_tail(&path, 128_000)).unwrap_or_default()
    }

    fn copy_full_log(&mut self, name: &str) {
        let result = self.log_path(name).and_then(|path| {
            let file = File::open(path)?;
            let len = file.metadata()?.len();
            let mut bytes = Vec::new();
            file.take(len).read_to_end(&mut bytes)?;
            Ok(String::from_utf8_lossy(&bytes).replace('\0', ""))
        });
        let text = match result {
            Ok(text) if !text.is_empty() => text,
            Ok(_) => { self.toast("The log is still empty."); return; }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                self.toast("The log is still empty.");
                return;
            }
            Err(error) => { self.toast(format!("Could not read the log: {error}")); return; }
        };
        if copy_unicode(self.hwnd, &log_view::clipboard_text(&text)) {
            self.toast(format!("Copied log: {}", name.trim_end_matches(".log")));
        } else {
            self.toast("Could not copy to the clipboard. Try again.");
        }
    }

    fn log(&mut self, msg: impl Into<String>) {
        let msg = msg.into();
        self.activity.push_front(msg.clone());
        self.activity.truncate(200);
        if self._lock.is_some() {
            if let Ok(mut file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.root.join("Logs/launcher.log"))
            {
                let _ = writeln!(file, "{msg}");
            }
        }
    }

    fn writable(&mut self) -> bool {
        if self._lock.is_some() {
            true
        } else {
            self.toast("The workspace is open elsewhere or is read-only.");
            false
        }
    }

    fn save(&mut self, next: Config, restore: bool) -> bool {
        if !self.writable() {
            return false;
        }
        if !self.config_valid && !restore {
            self.toast("Restore a backup before changing settings.");
            return false;
        }
        match storage::write_config(&self.root.join("Config/settings.json"), &next) {
            Ok(()) => {
                let refresh_bridges = self.config.external_mcp != next.external_mcp
                    || self.config.link_rea != next.link_rea
                    || self.config.link_wiki != next.link_wiki
                    || self.config.link_remotion != next.link_remotion
                    || self.config.link_higgsfield != next.link_higgsfield
                    || self.config.link_n8n != next.link_n8n
                    || self.config.link_comfy != next.link_comfy
                    || self.config.link_browser_use != next.link_browser_use
                    || self.config.chatgpt_default != next.chatgpt_default
                    || self.config.llm_default != next.llm_default
                    || self.config.llm_contexts != next.llm_contexts
                    || ["rea", "llm-wiki", "remotion", "n8n", catalog_view::COMFY_RUNTIME, "comfyui-portable"].iter().any(|id| {
                        self.config.profiles.get(*id) != next.profiles.get(*id)
                    });
                self.config = next;
                self.config_valid = true;
                if refresh_bridges { self.sync_live_bridges(); }
                true
            }
            Err(e) => {
                self.toast(format!("Could not save: {e}"));
                false
            }
        }
    }

    fn sync_live_bridges(&mut self) {
        let cloud = self.chatgpt.as_ref().map(chatgpt::Service::connection);
        let mut errors = Vec::new();
        for tab in &self.tabs {
            let (Some(bridge), Some(process)) = (&tab.bolt_bridge, &tab.process) else { continue; };
            let router = process.router();
            if let Err(error) = bridge.reload(&self.root, &self.config, router.as_deref(), cloud) {
                errors.push(format!("{}: could not refresh shared resources: {error}", tab.title));
            }
        }
        for error in errors { self.log(error); }
    }

    fn native_shared_app_open(&self) -> bool {
        self.tabs.iter().any(|tab| skills::is_skill_target(&tab.id))
    }

    fn shared_configuration_in_use(&self) -> bool {
        self.native_shared_app_open() || self.cloud_agent_sessions.iter().any(Option::is_some)
    }

    fn start_cloud_agent(&mut self, agent: cloud_agents::Agent, operation: cloud_agents::Operation) {
        if !self.writable() { return; }
        if !self.config_valid {
            self.toast("Restore the configuration before opening the agent.");
            return;
        }
        if self.cloud_agent_installs[agent as usize].is_some() { return; }
        if self.cloud_agent_sessions[agent as usize].is_some() {
            self.toast(format!("Close the {} window before continuing.", agent.title()));
            return;
        }
        if matches!(operation, cloud_agents::Operation::Open) && self.skill_busy() {
            self.toast("Wait for the skills update to finish.");
            return;
        }
        let Some(executable) = agent.executable(&self.root, &self.config) else {
            if matches!(operation, cloud_agents::Operation::Login) {
                let root = self.root.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || { let _ = tx.send(cloud_agents::install(&root, agent)); });
                self.cloud_agent_installs[agent as usize] = Some(rx);
            } else {
                self.toast(format!("Click Connect to install {}.", agent.title()));
            }
            return;
        };
        self.launch_cloud_agent(agent, operation, &executable);
    }

    fn launch_cloud_agent(&mut self, agent: cloud_agents::Agent, operation: cloud_agents::Operation, executable: &Path) {
        match cloud_agents::start(&self.root, &self.config, agent, operation, executable) {
            Ok(child) => self.cloud_agent_sessions[agent as usize] = Some((child, operation)),
            Err(error) => self.toast(format!("{}: {error}", agent.title())),
        }
    }

    fn poll_cloud_agents(&mut self) -> bool {
        use cloud_agents::Operation::{Login, Logout, Open};
        use std::sync::mpsc::TryRecvError;
        let mut changed = false;
        for agent in cloud_agents::AGENTS {
            let index = agent as usize;
            if let Some(rx) = &self.cloud_agent_installs[index] {
                let result = match rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => Some(Err("Installation interrupted.".into())),
                };
                if let Some(result) = result {
                    self.cloud_agent_installs[index] = None;
                    match result {
                        Ok(path) if !self.close_after_operation => self.launch_cloud_agent(agent, Login, &path),
                        Ok(_) => {}
                        Err(error) => self.toast(format!("{}: {error}", agent.title())),
                    }
                    changed = true;
                }
            }
            let Some((child, operation)) = &mut self.cloud_agent_sessions[index] else { continue; };
            let operation = *operation;
            let status = match child.try_wait() {
                Ok(None) => continue,
                Ok(Some(status)) => Ok(status),
                Err(error) => Err(error.to_string()),
            };
            self.cloud_agent_sessions[index] = None;
            let outcome = match status {
                Ok(status) if status.success() => match operation {
                    Login => agent.save_connection(&self.root, true).map(|_| "Account connected."),
                    Logout => agent.save_connection(&self.root, false).map(|_| "Account disconnected."),
                    Open => { changed = true; continue; }
                },
                Ok(status) => Err(format!("Operation ended with {status}.")),
                Err(error) => Err(error),
            };
            match outcome {
                Ok(message) => self.toast(format!("{}: {message}", agent.title())),
                Err(error) => {
                    self.log(format!("{}: {error}", agent.title()));
                    self.toast(format!("{}: operation failed. See Logs.", agent.title()));
                }
            }
            changed = true;
        }
        changed
    }

    fn mcp_edit_allowed(&mut self)->bool {
        if !self.writable() || self.skill_busy(){return false;}
        if self.shared_configuration_in_use(){
            self.toast("Close any open agents before changing MCP servers.");return false;
        }
        true
    }
    fn register_external_mcp(&mut self, mut rows:std::collections::BTreeMap<String,peartolauncher::ExternalMcp>) -> bool {
        let mut next=self.config.clone();
        if rows.keys().any(|key|next.external_mcp.contains_key(key)) {
            if unsafe{MessageBoxW(self.hwnd,wide("Replace servers with matching names? The new configurations will require authorization again.").as_ptr(),wide("MCP Manager").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return false;}
        }
        if next.external_mcp.keys().chain(rows.keys()).collect::<std::collections::BTreeSet<_>>().len()>64{self.toast("Up to 64 custom MCP servers are supported.");return false;}
        for spec in rows.values_mut() { spec.enabled = false; }
        next.external_mcp.extend(rows);
        if !self.save(next,false) { return false; }
        self.toast("Servers registered and switched off.");
        true
    }
    fn set_list_position(&mut self, bar: ListBar, y: i32, grab: i32) {
        let travel = bar.track.bottom - bar.track.top - (bar.thumb.bottom - bar.thumb.top);
        let pos = list_scroll::position(y - bar.track.top - grab, travel, bar.max);
        match bar.pane {
            list_scroll::Pane::Activities => self.list_offset = pos,
            list_scroll::Pane::LogSources => self.log_sources_offset = pos,
            list_scroll::Pane::LogOutput => self.list_offset = bar.max.saturating_sub(pos),
        }
        self.focus = None;
    }

    fn log_open(&self) -> bool { self.page == 2 && self.selected.is_none() && self.view.is_none() }

    fn begin_log_selection(&mut self, x:i32, y:i32) -> bool {
        if !self.log_open() { return false; }
        let Some(frame) = &self.log_frame else { return false; };
        if !frame.contains(x,y) { return false; }
        self.focus = None;
        self.log_selection = frame.point(x,y).map(|point| log_view::Selection {
            source:frame.source.clone(), text:frame.text.clone(), anchor:point,end:point,dragging:true,
        });
        self.log_selection.is_some()
    }
    fn drag_log_selection(&mut self,x:i32,y:i32) {
        let Some(sel) = self.log_selection.as_mut().filter(|s|s.dragging) else {return;};
        if let Some(frame) = &self.log_frame {
            if frame.source != sel.source || frame.text != sel.text { return; }
            if let Some(point) = frame.point(x,y) {sel.end = point;}
            if y < frame.top { self.list_offset = (self.list_offset+1).min(self.log_output_max); }
            else if y >= frame.bottom { self.list_offset = self.list_offset.saturating_sub(1); }
        }
    }
    fn end_log_selection(&mut self) -> bool {
        if !self.log_selection.as_ref().is_some_and(|s|s.dragging) { return false; }
        if let Some(s) = self.log_selection.as_mut() {s.dragging=false;}
        if self.log_selection.as_ref().is_some_and(|s|s.anchor==s.end) {self.log_selection=None;}
        true
    }
    fn copy_log_selection(&mut self) -> bool {
        if !self.log_open() { return false; }
        let Some(sel) = &self.log_selection else {return false;};
        if sel.selected().is_empty() { return false; }
        let text = log_view::clipboard_text(sel.selected());
        if copy_unicode(self.hwnd,&text) { self.log_selection = None; }
        else { self.toast("Could not copy to the clipboard. Try again."); }
        true
    }

    fn sidebar_width(&self, w: i32) -> i32 {
        if self.sidebar_hidden { 0 } else { ui::sidebar(w) }
    }

    fn has_top_bar(&self) -> bool {
        self.sidebar_hidden || !self.tabs.is_empty()
    }

    fn page(&mut self, page: usize) {
        self.log_selection = None;
        self.log_frame = None;
        self.page = page.min(PAGES.len()-1);
        self.list_drag = None;
        self.list_bars.clear();
        self.settings_scroll = 0;
        self.view = None;
        self.detail_scroll = 0;
        self.selected = None;
        self.list_offset = 0;
        self.reset_fields();
        if page == 2 {
            self.log_sources_offset = 0;
            self.log_file = self.jobs.iter().rev().find_map(|job| {
                (!job.finished && job.rx.is_some()).then_some(job.install).flatten()
                    .map(|i| format!("{}-install.log", self.entries[i].id))
            });
        }
    }
    fn settings_open(&self) -> bool {
        self.page == 3 && self.selected.is_none() && self.view.is_none()
    }
    fn zoom_catalog(&mut self, steps: i32) {
        let old = catalog_view::normalized_zoom(self.config.catalog_zoom);
        let zoom = (old + steps.saturating_mul(10)).clamp(70,160);
        if old == zoom { return; }
        let mut r=RECT::default();
        unsafe { GetClientRect(self.hwnd,&mut r); }
        let width=(r.right-self.sidebar_width(r.right)-75).max(1);
        let (oc,_,oh)=catalog_view::grid_layout_zoom(width,old);
        let (nc,_,nh)=catalog_view::grid_layout_zoom(width,zoom);
        let first=(self.offset/(oh+catalog_view::CARD_GAP))*oc;
        let mut next=self.config.clone(); next.catalog_zoom=zoom;
        if self.save(next,false) {
            self.offset=(first/nc)*(nh+catalog_view::CARD_GAP);
            self.focus=None;
        }
    }
    fn refresh_models(&mut self) {
        if self.model_rx.is_some() { return; }
        self.model_scanned = false;
        let root = self.root.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || { let _ = tx.send(models::scan(&root)); });
        self.model_rx = Some(rx);
    }

    fn reset_fields(&mut self) {
        for hwnd in self.fields.drain(..) {
            unsafe {
                DestroyWindow(hwnd);
            }
        }
        self.focus = None;
        unsafe {
            SetFocus(self.hwnd);
        }
    }
    fn edit_fields(&mut self, values: &[String], secret: Option<usize>) {
        for (i, value) in values.iter().enumerate() {
            let hwnd = unsafe { make_field(self.hwnd, FIRST_FIELD + i as u16, Some(i) == secret) };
            unsafe {
                SendMessageW(hwnd, WM_SETFONT, self.field_font as usize, 0);
                set_text(hwnd, value);
            }
            self.fields.push(hwnd);
        }
    }
    fn field(&self, index: usize) -> String {
        self.fields
            .get(index)
            .map(|&w| unsafe { get_text(w) })
            .unwrap_or_default()
    }
    fn catalog_drawer_open(&self) -> bool {
        self.page == 0 && self.selected.is_none() && matches!(self.view, Some(View::Detail(_) | View::CatalogPack(_) | View::ComfyLaunch(..)))
    }
    fn detail(&mut self, index: usize) {
        if !self.resource_has_details(index) { return; }
        self.open_detail(index);
    }

    fn open_detail(&mut self, index: usize) {
        if let Some(&workflow_index) = catalog_view::workflow_indexes(&self.entries[index].id)
            .iter().find(|&&i| storage::workflow_models(i).is_none())
        {
            self.read_workflow_requirements(workflow_index);
            self.refresh_models();
        }
        self.detail_scroll = 0;
        self.reset_fields();
        self.view = Some(View::Detail(index));
        self.list_offset = 0;
    }

    fn read_workflow_requirements(&mut self, index: usize) {
        let path = self.root.join("Config/Workflows").join(storage::WORKFLOWS[index].1);
        match workflow::requirements(&path) {
            Ok(required) => {
                self.workflow_requirements = required;
                self.workflow_error = None;
            }
            Err(error) => {
                self.workflow_requirements.clear();
                self.workflow_error = Some(error);
            }
        }
    }
    fn edit_profile(&mut self, entry: Option<usize>) {
        self.edit_named_profile(entry, None);
    }

    fn edit_named_profile(&mut self, entry: Option<usize>, external: Option<String>) {
        self.reset_fields();
        let id = entry
            .map(|i| self.entries[i].id.as_str())
            .or(external.as_deref())
            .unwrap_or("");
        let name = entry
            .map(|i| self.entries[i].name.clone())
            .unwrap_or_else(|| "External service".into());
        let profile = self.config.profiles.get(id).cloned().unwrap_or(Profile {
            name,
            ..Default::default()
        });
        self.edit_fields(
            &[
                profile.name,
                profile.program,
                profile.args,
                profile.cwd,
                profile.endpoint,
                profile.health,
                if profile.conpty {
                    "conpty".into()
                } else if profile.terminal {
                    "text".into()
                } else {
                    String::new()
                },
            ],
            None,
        );
        self.view = Some(View::Edit(entry, external));
    }

    fn runtime_ready(&self, id: &str) -> bool {
        if id == job_queue::LLAMA_RUNTIME {
            // Engine validation does not require downloading a GGUF model.
            return atomic_router::engine(&self.root, &self.config).is_ok();
        }
        self.config.profiles.get(id).is_some_and(|profile| {
            // Do not overwrite a working manually configured web service.
            web_url(&profile.endpoint).is_some() && (profile.program.is_empty()
                || workspace::resolve(&self.root, &profile.program).is_file())
        })
    }

    fn runtime_pending(&self, id: &str) -> bool {
        self.jobs.iter().any(|job| !job.finished && job.install.is_some_and(|i| self.entries[i].id == id))
    }

    fn ensure_runtime(&mut self, id: &str) -> bool {
        if self.runtime_ready(id) || self.runtime_pending(id) { return true; }
        let Some(index) = self.entries.iter().position(|e| e.id == id) else {
            self.toast(format!("Runtime {id} is unavailable in the catalog."));
            return false;
        };
        self.queue_install(index);
        self.runtime_pending(id)
    }

    fn ensure_install_requirements(&mut self, index: usize) -> bool {
        let entry = &self.entries[index];
        [catalog_view::required_runtime(entry), job_queue::agent_runtime(&entry.id)]
            .into_iter().flatten().all(|runtime| self.ensure_runtime(runtime))
    }

    fn queue_workflow(&mut self, workflow: usize) {
        if !self.writable() || !self.ensure_runtime(catalog_view::COMFY_RUNTIME) { return; }
        if let Some((id, files)) = storage::workflow_models(workflow)
            && let Some(index) = self.entries.iter().position(|e| e.id == id)
        {
            self.queue_files(index, |file| files.is_empty() || files.contains(&file));
        } else {
            self.toast("ComfyUI is installed or queued. This workflow needs no separate pack.");
        }
    }

    fn queue(&mut self, index: usize, only: Option<usize>) {
        self.queue_files(index, |i| only.is_none_or(|specific| i == specific));
    }

    fn queue_files(&mut self, index: usize, selected: impl Fn(usize) -> bool) {
        if !self.writable() { return; }
        if let Some(runtime) = catalog_view::required_runtime(&self.entries[index]) {
            if !self.ensure_runtime(runtime) { return; }
        }
        let files = (0..self.entries[index].files.len()).filter(|&i| selected(i))
            .map(|i| (index, i)).collect();
        let label = self.entries[index].name.clone();
        self.queue_selection(files, &label);
    }

    fn queue_pack(&mut self, pack: usize) {
        let files = catalog_view::pack_files(&self.entries, pack);
        self.queue_selection(files, catalog_view::PACKS[pack].name);
    }

    fn queue_selection(&mut self, files: Vec<(usize, usize)>, label: &str) {
        if !self.writable() { return; }
        let mut planned = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for (index, file_index) in files {
            let entry = &self.entries[index];
            let file = &entry.files[file_index];
            let Some(path) = storage::destination(&self.root, entry, file) else {
                self.toast("Invalid file destination.");
                return;
            };
            if path.is_file() || self.jobs.iter().any(|j| j.request.path == path && !j.finished)
                || !seen.insert(path.clone()) { continue; }
            planned.push((index, file_index, path));
        }
        if planned.is_empty() {
            self.toast("The selected files are already present or queued. Any required runtime has been queued.");
            return;
        }
        let count = planned.len();
        for (index, file_index, path) in planned {
            let entry = &self.entries[index];
            let file = &entry.files[file_index];
            self.pending.push_back(self.jobs.len());
            self.jobs.push(Job {
                install: None,
                skill: None,
                request: Download {
                    label: format!("{} · {}", entry.name, file.name),
                    root: self.root.clone(), url: file.url.clone(), path,
                    sha256: file.sha256.clone(), cancel: Arc::new(AtomicBool::new(false)),
                },
                phase: "In coda".into(), received: 0, total: None,
                finished: false, failed: false, rx: None, installer_downloads: Vec::new(),
            });
        }
        let msg = format!("{label}: added {count} files to the Activity queue.");
        self.log(msg.clone());
        self.toast(msg);
    }

    fn skill_busy(&self) -> bool {
        self.blender_setup.is_some() || self.skill_rx.is_some() || self.jobs.iter().any(|j| !j.finished && j.skill.is_some())
    }

    fn has_active_download(&self) -> bool {
        self.jobs.iter().any(|job| {
            !job.finished && job.rx.is_some()
                && (job.install.is_none() || job.phase == "Download")
        })
    }

    fn has_active_installation(&self) -> bool {
        self.blender_setup.is_some()
            || self.cloud_agent_installs.iter().any(Option::is_some)
            || self.comfy_mcp_setup.is_some()
            || self.jobs.iter().any(|job| {
                !job.finished && job.rx.is_some()
                    && (job.skill.is_some() || (job.install.is_some() && job.phase != "Download"))
            })
    }

    fn installation_indicator_active(&self) -> bool {
        !self.has_active_download() && self.has_active_installation()
    }

    fn operation_blocks_exit(&self) -> bool {
        self.blender_setup.is_some() || self.skill_rx.is_some() || self.preparing.is_some()
            || self.cloud_agent_installs.iter().any(Option::is_some)
            || self.jobs.iter().any(|job| job.skill.is_some() && !job.finished && job.rx.is_some())
    }

    fn close_request(&mut self) -> CloseRequest {
        if self.close_after_operation {
            CloseRequest::AlreadyScheduled
        } else if let Some((_, cancel)) = &self.higgsfield_login {
            cancel.store(true, Ordering::Release);
            self.toast("Cancelling Higgsfield sign-in…");
            CloseRequest::CanceledLogin
        } else if self.chatgpt_rx.is_some() {
            if let Some(cancel) = &self.chatgpt_cancel {
                cancel.store(true, Ordering::Release);
            }
            self.toast("Cancelling ChatGPT sign-in…");
            CloseRequest::CanceledLogin
        } else if self.operation_blocks_exit() {
            CloseRequest::ConfirmAfterOperation
        } else if self.comfy_mcp_setup.is_some() || self.ocr.task.is_some() || self.jobs.iter().any(|job| !job.finished) {
            CloseRequest::ConfirmInterrupt
        } else {
            CloseRequest::Ready
        }
    }

    fn queue_skill(&mut self, skill: skills::Skill) {
        if !self.writable() || self.skill_rx.is_some() { return; }
        if self.shared_configuration_in_use() {
            self.toast("Close any open agents before updating skills."); return;
        }
        let Some(index) = self.entries.iter().position(|e| e.id == skill.id) else { return; };
        if self.jobs.iter().any(|j| !j.finished && j.install == Some(index)) { return; }
        self.pending.push_back(self.jobs.len());
        self.jobs.push(Job {
            request: Download { label: format!("Install or update {}", skill.name), root: self.root.clone(),
                path: self.root.join("Config/OnlineSkills").join(skill.id), url: String::new(),
                sha256: String::new(), cancel: Arc::new(AtomicBool::new(false)) },
            install: Some(index), skill: Some(skill), phase: "In coda".into(),
            received: 0, total: None, rx: None, installer_downloads: Vec::new(), finished: false, failed: false,
        });
        self.show_log(&format!("{}-install.log", skill.id));
        self.toast(format!("Added {} to the Activity queue.", skill.name));
    }

    fn router_in_use(&self) -> bool {
        self.tabs.iter().any(|t| t.process.as_ref().is_some_and(|p| p.owns_router()))
    }

    fn queue_install(&mut self, index: usize) {
        if self.skill_rx.is_some() {self.toast("An agent operation is in progress.");return;}
        if !self.writable() {
            return;
        }
        let entry = &self.entries[index];
        if self.tabs.iter().any(|tab| tab.id == entry.id || (matches!(entry.id.as_str(), "browser-use" | "rea" | "llm-wiki") && skills::is_shared_client(&tab.id))) || (entry.id == "llama-cpp-cuda-dflash2" && self.router_in_use()) {
            self.toast("Close the application before updating. For Browser Use, close the agents too.");
            return;
        }
        if !installer::supported(&entry.id)
            || self
                .jobs
                .iter()
                .any(|job| job.install == Some(index) && !job.finished)
        {
            return;
        }
        let agent_runtime = job_queue::agent_runtime(&entry.id);
        if !self.ensure_install_requirements(index) { return; }
        let waiting_for_llama = agent_runtime.is_some_and(|runtime| !self.runtime_ready(runtime));
        let entry = &self.entries[index];
        let install_log = format!("{}-install.log", entry.id);
        self.pending.push_back(self.jobs.len());
        self.jobs.push(Job {
            request: Download {
                label: format!("Install {}", entry.name),
                root: self.root.clone(),
                path: self.root.join("Apps").join(&entry.id),
                url: String::new(),
                sha256: String::new(),
                cancel: Arc::new(AtomicBool::new(false)),
            },
            install: Some(index),
            skill: None,
            phase: if waiting_for_llama { "Attesa llama.cpp".into() } else { "In coda".into() },
            received: 0,
            total: None,
            rx: None,
            installer_downloads: Vec::new(),
            finished: false,
            failed: false,
        });
        self.show_log(&install_log);
        self.toast("Installation added to the Activity queue.");
    }

    fn llm_path(&self, id: &str) -> Option<PathBuf> {
        let entry = self.entries.iter().find(|e| e.id == id)?;
        storage::destination(&self.root, entry, entry.files.first()?)
    }

    fn llm_file_ready(&self, id: &str) -> bool {
        self.llm_path(id).is_some_and(|p| {
            !self.jobs.iter().any(|j| !j.finished && j.request.path == p)
                && p.is_file()
        })
    }

    fn ocr_pack_ready(&self) -> bool {
        self.ocr_model_paths().is_some()
    }

    fn ocr_model_paths(&self) -> Option<Vec<(&'static str, PathBuf)>> {
        ocr::Variant::for_config(&self.config).files(!self.config.ocr_no_dspark)
            .map(|(flag, id)| {
                let entry = self.entries.iter().find(|entry| entry.id == id)?;
                let file = entry.files.first()?;
                let path = storage::destination(&self.root, entry, file)?;
                (!self.jobs.iter().any(|job| !job.finished && job.request.path == path)
                    && path.metadata().is_ok_and(|m| m.is_file() && m.len() == file.bytes)
                    && atomic_router::valid_gguf(&self.root, &path)).then_some((flag, path))
            }).collect()
    }

    fn ocr_install_pending(&self) -> bool {
        self.jobs.iter().any(|job| !job.finished && job.install.is_some_and(|i| self.entries[i].id == ocr::ID))
    }

    fn start_tab(&mut self, entry: Option<usize>, external: Option<String>) {
        self.start_tab_configured(entry, external, None, None);
    }

    fn start_tab_configured(
        &mut self,
        entry: Option<usize>,
        external: Option<String>,
        comfy_mode: Option<installer::ComfyMode>,
        workflow_index: Option<usize>,
    ) {
        self.start_tab_checked(entry, external, comfy_mode, workflow_index, false);
    }

    fn start_tab_checked(
        &mut self,
        entry: Option<usize>,
        external: Option<String>,
        comfy_mode: Option<installer::ComfyMode>,
        workflow_index: Option<usize>,
        kimodo_checked: bool,
    ) {
        if !self.writable() {
            return;
        }
        let id = entry
            .map(|i| self.entries[i].id.clone())
            .or(external.clone())
            .unwrap_or_default();
        if peartolauncher::safe_relative(&id).is_none() || id.contains('/') {
            return;
        }
        if skills::is_shared_client(&id) && (self.chatgpt_rx.is_some() || self.skill_busy()) {
            self.toast("Wait for the agent operation to finish.");
            return;
        }
        if skills::is_shared_client(&id) && self.runtime_pending(&id) {
            self.toast("Wait for the agent installation to finish.");
            return;
        }
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == id) {
            if let Some(i) = workflow_index { self.tabs[index].pending_workflow = Some(PendingWorkflow::new(i)); }
            self.select_tab(index);
            return;
        }
        if id=="rea" && self.config.profiles.get(&id).is_some_and(|p|p.managed) {
            self.act(Action::McpCheck("rea".into())); return;
        }
        let Some(mut profile) = self.config.profiles.get(&id).cloned() else {
            if id == "bolt-diy" { if let Some(i)=entry { self.queue_install(i); return; } }
            self.edit_named_profile(entry, external);
            return;
        };
        if id == "kimodo" && profile.managed && !kimodo_checked
            && !kimodo_access::Task::uses_external_encoder()
        {
            if self.kimodo_access.is_some() {
                self.toast("A Kimodo access check is already in progress.");
            } else {
                self.begin_kimodo_access(false);
            }
            return;
        }
        // Old Bolt profiles may open the Pinokio launcher or a desktop/browser window.
        // Only migrate the known managed Node/Vite installation, never arbitrary executables.
        if id == "bolt-diy" {
            let cwd=workspace::resolve(&self.root,&profile.cwd);
            let exe=workspace::resolve(&self.root,&profile.program);
            if !profile.managed || !exe.file_name().is_some_and(|n|n.eq_ignore_ascii_case("node.exe"))
                || !cwd.join("node_modules/vite/bin/vite.js").is_file()
                || !cwd.join(installer::BOLT_AGENT_FIX_MARKER).is_file() {
                self.toast("bolt.diy: install the integrated version from the catalog. The old profile cannot be launched.");
                if let Some(i)=entry { self.queue_install(i); } return;
            }
            profile.args=installer::BOLT_ARGS.into();
            profile.endpoint="http://127.0.0.1:5173".into();
            profile.health="/api/configured-providers".into();
            profile.terminal=false;profile.conpty=false;
        }
        if id == "pinokio" && profile.managed && profile.endpoint.is_empty() {
            if let Some(index) = entry {
                self.queue_install(index);
                self.toast("Pinokio: the integrated version update is queued. Open it when the update finishes.");
            } else { self.toast("Update Pinokio from the catalog to open it in the launcher window."); }
            return;
        }
        if id == "comfyui-easy-install" && profile.managed {
            let Some(mode) = comfy_mode else {
                if let Some(index) = self.entries.iter().position(|e| e.id == id) {
                    self.reset_fields();
                    self.selected = None;
                    self.detail_scroll = 0;
                    self.view = Some(View::ComfyLaunch(index, workflow_index));
                }
                return;
            };
            if let Err(error) = installer::configure_comfy_mode(&self.root, &mut profile, mode) {
                self.toast(format!("ComfyUI launch mode: {error}"));
                return;
            }
        }
        if skills::is_shared_client(&id) && self.jobs.iter().any(|j| !j.finished && j.install.is_some_and(|i| matches!(self.entries[i].id.as_str(), "browser-use" | "rea" | "llm-wiki"))) {
            self.toast("Wait for the MCP installation to finish before opening the agents."); return;
        }
        if id == job_queue::LLAMA_RUNTIME {
            self.toast("llama.cpp is a dependency. Open DeepSeek Harness, Atomic Agent, or LLM Wiki."); return;
        }
        // Managed agents and LLM Wiki share one authenticated router and GPU model.
        let cloud = if profile.managed && skills::is_shared_client(&id) {self.chatgpt.as_ref().map(|s|s.connection().clone())}else{None};
        let mut agent_router = None;
        let mut agent_models = Vec::new();
        if skills::is_shared_client(&id) && profile.managed {
            agent_router = self.tabs.iter().find_map(|t| t.process.as_ref().and_then(|p| p.router()));
            if let Some(router) = &agent_router {
                let current = atomic_router::preset(&self.root, &self.config).map(|(_, aliases)| aliases).unwrap_or_default();
                let mut active = router.aliases().to_vec(); let mut expected = current.clone();
                active.sort(); expected.sort();
                if active != expected { self.toast("The LLM catalog changed. Close and reopen all agents to sync the models."); return; }
                agent_models = current;
            }
            else if let Ok((_, aliases)) = atomic_router::preset(&self.root, &self.config) { agent_models = aliases; }
            if !agent_models.is_empty() {
                if self.tabs.iter().any(|t| t.id=="llama-cpp-cuda-dflash2" && t.process.is_some()) || self.jobs.iter().any(|j| !j.finished && j.install.is_some_and(|i| self.entries[i].id=="llama-cpp-cuda-dflash2")) {
                    self.toast("Close llama.cpp or finish updating it before opening local agents."); return;
                }
                if let Err(error) = atomic_router::prerequisites(&self.root, &self.config) {
                    // Launch never queues installations; use the Catalog instead.
                    self.toast(error); return;
                }
                if let Some(i) = agent_models.iter().position(|m| m == &self.config.llm_default) { agent_models.swap(0,i); }
            } else if id == "atomic-agent" && self.config.atomic_router && cloud.is_none() {
                self.toast("No compatible GGUF model is installed."); return;
            }
        }
        if id == "atomic-agent" && profile.managed && profile.endpoint.is_empty() {
            if matches!(profile.args.trim(), "" | "tui") {
                profile.args="tui".into(); profile.terminal=true; profile.conpty=true;
            }
        }
        let dsh_web = id == "deepseek-harness" && profile.managed;
        if dsh_web {
            if let Err(error) = dsh_web::configure(&mut profile) {
                self.log(format!("DeepSeek Harness: could not configure startup: {error}"));
                self.toast(error); return;
            }
        }
        if let Err(error) = mcp::configure_agent(&self.root, &self.config, &id, &mut profile, &agent_models, cloud.as_ref()) {
            self.log(format!("{id}: could not configure integrations: {error}"));
            self.toast(format!("Agent integrations: {error}")); return;
        }
        if profile.managed && skills::is_shared_client(&id) {
            let status=mcp::registry_status(&self.root,&self.config,&id);
            self.log(format!("{id}: synced MCP configuration ({} servers registered)",status.len()));
            for line in status {self.log(format!("{id}: {line}"));}
        }
        if profile.managed && installer::audio_model_id(&id).is_some() && !installer::audio_model_ready(&self.root,&self.entries,&id) {
            self.toast("The audio model is incomplete. Click Install on its card to recover the files.");
            return;
        }
        let document_panel = id == ocr::ID && profile.managed;
        if document_panel {
            let Some(files) = self.ocr_model_paths() else {
                self.toast(
                    "The MiniCPM-OCR pack is incomplete or invalid. Click Install on the MiniCPM-OCR card to recover the files.",
                );
                return;
            };
            profile.args = ocr::server_args(&files);
            profile.endpoint = ocr::ENDPOINT.into();
            profile.health = "/health".into();
        }
        if matches!(
            id.as_str(),
            "comfyui-portable" | "comfyui-easy-install" | "minimax-h3-synctile"
        ) && profile.managed
            && let Err(error) = installer::configure_comfy(&self.root, &id, &mut profile)
        {
            self.toast(format!("Could not configure ComfyUI: {error}"));
            return;
        }
        if !profile.endpoint.is_empty() && !profile.terminal {
            if !document_panel && let Err(error) = workspace::webview_version() {
                self.toast(error);
                return;
            }
            if !profile.program.is_empty() && workspace::port_occupied(&profile.endpoint) {
                self.toast("The service port is already in use.");
                return;
            }
        }
        if id == "llm-wiki" && profile.managed {
            if let Err(error) = workspace::webview_version() { self.toast(error); return; }
            if let Err(error) = wiki_models::ensure_closed(&self.root, &profile) { self.toast(error); return; }
        }
        let mut tab = Tab {
            id,
            title: profile.name.clone(),
            endpoint: profile.endpoint.clone(),
            health: None,
            health_url: None,
            next_probe: Instant::now(),
            browser: None,
            ocr_ready: document_panel.then_some(false),
            pending_workflow: workflow_index.map(PendingWorkflow::new),
            bolt_bridge: None,
            dsh_deadline: dsh_web.then(|| Instant::now() + Duration::from_secs(180)),
            process: None,
            terminal: profile.terminal,
            embedded_terminal: false,
            status: String::new(),
            last_cpu: None,
            cpu_load: None,
            ram: None,
        };
        if !profile.program.is_empty() {
            if !agent_models.is_empty() && agent_router.is_none() {
                match atomic_router::Router::start(&self.root, &self.config) {
                    Ok(router) => agent_router = Some(std::rc::Rc::new(router)),
                    Err(error) => {
                        self.log(format!("{}: could not start the local router: {error}", tab.title));
                        self.toast(format!("Local router: {error}")); return;
                    }
                }
            }
            if matches!(tab.id.as_str(), "bolt-diy" | "n8n") && profile.managed {
                match bolt_bridge::Bridge::start(&self.root,&self.config,agent_router.as_deref(),cloud.as_ref()) {
                    Ok(Some(bridge))=>{self.log(format!("{}: {} shared models",tab.id,bridge.count()));self.log(format!("{}: {} MCP servers and {} shared skill instructions",tab.id,bridge.mcp_count(),bridge.skill_count()));tab.bolt_bridge=Some(bridge);},
                    Ok(None)=>self.log(format!("{}: no local or ChatGPT model is available",tab.id)),
                    Err(e)=>{self.toast(e);return;}
                }
            }
            if tab.id == "llm-wiki" && profile.managed {
                let key = agent_router.as_ref().map(|r|r.key()).unwrap_or("");
                if let Err(error) = wiki_models::configure(&self.root, &self.config, &agent_models, key, cloud.as_ref()) {
                    self.log(format!("LLM Wiki: could not configure models: {error}"));
                    self.toast(format!("LLM Wiki: {error}")); return;
                }
                self.log(format!("LLM Wiki: {} local LLM presets synced", agent_models.len()));
            }
            match workspace::spawn_managed(&self.root, &tab.id, &profile, agent_router, cloud.as_ref(), tab.bolt_bridge.as_ref()) {
                Ok(process) => tab.process = Some(process),
                Err(e) => {
                    self.toast(format!("Could not start: {e}"));
                    self.log(format!("{}: {e}", profile.name));
                    self.show_log(&format!("{}.log", tab.id));
                    return;
                }
            }
        }
        if dsh_web {
            tab.status = "Starting DeepSeek Harness. Waiting for the web interface…".into();
        } else if let Some(url) = tab.process.as_ref().and_then(|p| p.terminal_url()) {
            tab.embedded_terminal = true;
            let browser_dir = self.root.join("WebView2").join(&tab.id);
            match storage::managed_dir(&self.root, &browser_dir) {
                Ok(()) => {
                    tab.status = "Opening web tab…".into();
                    tab.browser = Some(workspace::create_browser(
                        self.hwnd, &browser_dir, &self.root.join("Downloads"), url,
                    ));
                }
                Err(error) => tab.status = error.to_string(),
            }
        } else if tab.terminal {
            tab.status = "Terminal started".into();
        } else if !tab.endpoint.is_empty() {
            tab.status = "Checking the endpoint…".into();
            let health = web_url(&profile.endpoint).and_then(|url| {
                if profile.health.is_empty() {
                    Some(url)
                } else {
                    url.join(&profile.health).ok()
                }
            });
            if let Some(health) = health {
                tab.health_url = Some(health.to_string());
                tab.health = Some(workspace::check(
                    health.to_string(),
                    String::new(),
                    if tab.process.is_some() { 36 } else { 1 },
                    tab.id == "n8n" && tab.bolt_bridge.is_some(),
                ));
            }
        } else {
            tab.status = if tab.id == "llm-wiki" { "LLM Wiki native window started.".into() } else { "External window started.".into() };
        }
        self.log(format!("{}: launch requested{}", tab.title,
            comfy_mode.map(|mode| format!(" · {}", mode.label())).unwrap_or_default()));
        self.show_log(&format!("{}.log", tab.id));
        if tab.process.as_ref().is_some_and(|p| p.owns_router()) { self.show_log("atomic-router.log"); }
        let prepare_comfy_mcp = profile.managed && matches!(tab.id.as_str(), additional_mcp::COMFY | "comfyui-portable");
        self.tabs.push(tab);
        self.select_tab(self.tabs.len() - 1);
        if prepare_comfy_mcp { self.start_comfy_mcp_setup(false); }
    }

    fn select_tab(&mut self, i: usize) {
        self.log_selection = None;
        self.log_frame = None;
        if i >= self.tabs.len() {
            return;
        }
        self.reset_fields();
        self.selected = Some(i);
        if self.tabs[i].terminal && !self.tabs[i].embedded_terminal {
            self.edit_fields(&[String::new()], None);
        }
    }

    fn stop(&mut self, i: usize) {
        if i >= self.tabs.len() {
            return;
        }
        if let Some(process) = &self.tabs[i].process
            && let Err(error) = process.stop()
        {
            let message = format!("Could not stop {}: {error}", self.tabs[i].title);
            self.toast(&message);
            self.log(message);
            return;
        }
        let tab = self.tabs.remove(i);
        if tab.ocr_ready.is_some() {
            self.cancel_ocr();
        }
        if let Some(browser) = &tab.browser {
            workspace::close_browser(browser);
        }
        self.log(format!("{}: tab closed", tab.title));
        // Closing a tab or stopping its process also closes its log in the UI.
        // Keep installation logs and files on disk; the shared router stays visible
        // while any remaining tab owns it. A later launch calls show_log().
        let router_related = skills::is_agent(&tab.id)
            || tab.process.as_ref().is_some_and(|p| p.owns_router());
        for name in log_view::logs_on_tab_close(&tab.id, router_related, self.router_in_use()) {
            self.hide_log(&name);
        }
        if let Some(selected) = self.selected {
            if selected == i {
                self.page(self.page);
            } else if selected > i {
                self.selected = Some(selected - 1);
            }
        }
    }

    fn begin_kimodo_access(&mut self, login: bool) {
        let Some(profile) = self.config.profiles.get("kimodo").filter(|profile| profile.managed) else { return; };
        match kimodo_access::Task::start(&self.root, profile, login) {
            Ok(task) => {
                self.kimodo_access = Some(task);
                self.toast(if login { "Connecting to Hugging Face…" } else { "Checking access to the Kimodo model…" });
            }
            Err(error) => self.toast(format!("Kimodo: {error}")),
        }
    }

    fn poll_kimodo_access(&mut self) -> bool {
        use kimodo_access::Event;
        let Some(event) = self.kimodo_access.as_mut().and_then(kimodo_access::Task::poll) else { return false; };
        if let Event::Browser { url, code } = event {
            if !url.contains(&code) {
                let prompt = format!("Hugging Face code: {code}\n\nClick OK to copy it and open your browser. Paste it into the authorization page.");
                if unsafe { MessageBoxW(self.hwnd, wide(prompt).as_ptr(), wide("Sign in to Hugging Face").as_ptr(), MB_OKCANCEL | MB_ICONINFORMATION) } != IDOK {
                    self.kimodo_access = None;
                    return true;
                }
                if !copy_unicode(self.hwnd, &code) {
                    let prompt = format!("Your code is {code}. Enter it on the authorization page.");
                    unsafe { MessageBoxW(self.hwnd, wide(prompt).as_ptr(), wide("Sign in to Hugging Face").as_ptr(), MB_OK | MB_ICONINFORMATION); }
                }
            }
            if open_shell(self.hwnd, &url) {
                self.toast("Finish signing in to Hugging Face in your browser.");
            } else {
                self.kimodo_access = None;
                self.toast("Could not open the browser. Click Open to try again.");
            }
            return true;
        }
        self.kimodo_access = None;
        match event {
            Event::Ready => {
                if let Some(index) = self.entries.iter().position(|entry| entry.id == "kimodo") {
                    self.start_tab_checked(Some(index), None, None, None, true);
                }
            }
            Event::SignedIn => self.begin_kimodo_access(false),
            Event::SignIn => {
                let prompt = "The Kimodo text encoder requires a Hugging Face account. Sign in through your browser?";
                if unsafe { MessageBoxW(self.hwnd, wide(prompt).as_ptr(), wide("Sign in to Hugging Face").as_ptr(), MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION) } == IDYES {
                    self.begin_kimodo_access(true);
                }
            }
            Event::AccessRequired => {
                let prompt = "Your account does not have access to Meta Llama 3 8B Instruct. Open the model page? Once approved, click Open on the Kimodo card again.";
                if unsafe { MessageBoxW(self.hwnd, wide(prompt).as_ptr(), wide("Request model access").as_ptr(), MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION) } == IDYES
                    && !open_shell(self.hwnd, kimodo_access::MODEL_PAGE)
                {
                    self.toast("Could not open the model page.");
                }
            }
            Event::InvalidEnvironmentToken => self.toast("The Hugging Face environment token has expired or is invalid."),
            Event::InvalidBrowserLink => self.toast("Hugging Face returned an unrecognized sign-in link."),
            Event::CheckFailed => self.toast("Could not verify access to the model. Click Open to try again."),
            Event::SignInFailed => self.toast("Hugging Face sign-in did not complete. Click Open to try again."),
            Event::Browser { .. } => unreachable!(),
        }
        true
    }

    fn cancel_ocr(&mut self) {
        if let Some(task) = &self.ocr.task {
            task.cancel.store(true, Ordering::Relaxed);
            self.ocr.status = "Cancelling…".into();
        }
    }

    fn poll_ocr(&mut self) -> bool {
        let mut changed = false;
        while let Some(event) = self.ocr.task.as_ref().map(|task| task.rx.try_recv()) {
            match event {
                Ok(ocr::Event::Phase(phase)) => self.ocr.status = phase.into(),
                Ok(ocr::Event::Consumed(paths)) => self.download_cleanup.get_or_insert_default().extend(paths),
                Ok(ocr::Event::Done(result)) => {
                    self.ocr.task = None;
                    match result {
                        Ok(files) => {
                            self.ocr.status = if files.pages == 1 { "1 page converted".into() } else { format!("{} pages converted", files.pages) };
                            self.ocr.result = Some(files);
                        }
                        Err(error) => self.ocr.status = error,
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.ocr.task = None;
                    self.ocr.status = "Conversion interrupted. See Logs.".into();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
            }
            changed = true;
        }
        changed
    }

    fn enable_comfy_mcp(&mut self) {
        let mut next = self.config.clone();
        next.link_comfy = true;
        next.agent_links_configured = true;
        if self.save(next, false) { self.toast("ComfyUI MCP is on."); }
    }

    fn start_comfy_mcp_setup(&mut self, enable: bool) {
        if let Some(task) = &mut self.comfy_mcp_setup {
            task.enable |= enable;
            return;
        }
        if additional_mcp::comfy_installed(&self.root) {
            if enable { self.enable_comfy_mcp(); }
            return;
        }
        let root = self.root.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        match std::thread::Builder::new().name("comfy-mcp-install".into()).spawn(move || {
            let _ = tx.send(installer::install_comfy_mcp(&root, &worker_cancel).map_err(|error| error.to_string()));
        }) {
            Ok(_) => {
                self.comfy_mcp_setup = Some(ComfyMcpSetup { rx, cancel, enable });
                self.show_log("comfy-mcp-install.log");
            }
            Err(error) => self.toast(error.to_string()),
        }
    }

    fn tick(&mut self) -> bool {
        let mut changed = self.poll_kimodo_access() | self.poll_ocr() | self.poll_cloud_agents();
        if let Some((receiver, _)) = &self.higgsfield_login {
            use std::sync::mpsc::TryRecvError;
            let result = match receiver.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("Higgsfield sign-in interrupted.".into())),
            };
            if let Some(result) = result {
                self.higgsfield_login = None;
                self.sync_live_bridges();
                self.toast(result.map_or_else(|e| e, |_| "Higgsfield connected. Turn on MCP in Account.".into()));
                changed = true;
            }
        }
        if let Some((result, enable)) = self.comfy_mcp_setup.as_ref().map(|task| (task.rx.try_recv(), task.enable)) {
            match result {
                Ok(Ok(downloads)) => {
                    self.comfy_mcp_setup = None;
                    self.download_cleanup.get_or_insert_default().extend(downloads);
                    self.hide_log("comfy-mcp-install.log");
                    if enable && additional_mcp::present(&self.root, &self.config, additional_mcp::COMFY) {
                        self.enable_comfy_mcp();
                    } else {
                        self.toast("ComfyUI connector ready.");
                        self.sync_live_bridges();
                    }
                    changed = true;
                }
                Ok(Err(error)) => {
                    self.comfy_mcp_setup = None;
                    self.log(format!("ComfyUI MCP: {error}"));
                    self.toast("ComfyUI MCP installation failed. See comfy-mcp-install.log.");
                    changed = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.comfy_mcp_setup = None;
                    self.toast("ComfyUI MCP installation interrupted.");
                    changed = true;
                }
                _ => {}
            }
        }
        if let Some(result)=self.chatgpt_rx.as_ref().map(|r|r.try_recv()) {
            match result {
                Ok(Ok(service))=>{self.chatgpt_rx=None;self.chatgpt_cancel=None;self.chatgpt=Some(service);self.sync_live_bridges();self.toast("ChatGPT connected.");changed=true;},
                Ok(Err(e))=>{self.chatgpt_rx=None;self.chatgpt_cancel=None;self.chatgpt=chatgpt::Service::restore(&self.root).ok().flatten();self.sync_live_bridges();self.toast(e);changed=true;},
                Err(std::sync::mpsc::TryRecvError::Disconnected)=>{self.chatgpt_rx=None;self.chatgpt_cancel=None;self.chatgpt=chatgpt::Service::restore(&self.root).ok().flatten();self.sync_live_bridges();self.toast("ChatGPT sign-in interrupted");changed=true;},
                _=>{}
            }
        }
        if let Some(result)=self.blender_setup.as_ref().map(|rx|rx.try_recv()) {
            match result {
                Ok(Ok((spec, downloads)))=>{
                    self.blender_setup=None;
                    if self.register_external_mcp(std::iter::once(("blender".to_owned(),spec)).collect()) {
                        self.download_cleanup.get_or_insert_default().extend(downloads);
                        let _ = installer::append_install_log(&self.root, "blender-mcp", "[Launcher] Installation complete");
                        self.hide_log("blender-mcp-install.log");
                        self.log("Blender: server and extension installed. Open Blender to check the connection.".to_owned());
                    } else {
                        let _ = installer::append_install_log(&self.root, "blender-mcp", "[Launcher] ERROR: failed to register the server");
                    }
                    changed=true;
                }
                Ok(Err(error))=>{self.blender_setup=None;let message=format!("Blender: {error}. See blender-mcp-install.log.");self.log(message.clone());self.toast(message);changed=true;}
                Err(std::sync::mpsc::TryRecvError::Disconnected)=>{
                    self.blender_setup=None;
                    let _ = installer::append_install_log(&self.root, "blender-mcp", "[Launcher] ERROR: installation interrupted");
                    self.toast("Blender installation interrupted.");
                    changed=true;
                }
                _=>{}
            }
        }
        let skill_reply = self.skill_rx.as_ref().map(|rx| rx.try_recv());
        match skill_reply {
            Some(Ok(result)) => {
                self.skill_rx = None;
                self.delegate_cancel = None;
                self.sync_live_bridges();
                let msg = match result { Ok(msg) => msg, Err(e) => format!("Agent operation: {e}") };
                self.log(msg.clone()); self.toast(msg); changed = true;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.skill_rx = None; self.delegate_cancel = None; self.toast("Agent operation interrupted."); changed = true;
            }
            _ => {}
        }
        if let Some(reply) = self.model_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.model_rx = None;
            match reply {
                Ok(files) => { self.model_files = files; self.model_scanned = true; self.list_offset = 0; },
                Err(error) => { self.model_scanned = false; self.toast(format!("Model inventory unavailable: {error}")); },
            }
            changed = true;
        }
        let mut logs = Vec::new();
        let mut activations = Vec::new();
        let mut completed_installs = Vec::new();
        let mut shared_skills_updated = false;
        for (job_index, job) in self.jobs.iter_mut().enumerate() {
            if let Some(rx) = &job.rx {
                loop {
                    match rx.try_recv() {
                        Ok(Event::Phase(phase)) => {
                            if job.phase != phase {
                                logs.push(format!("{}: {}", job.request.label, catalog_status::phase_detail(phase)));
                            }
                            if phase != "Verifica" && phase != "Download" {
                                job.received = 0;
                                job.total = None;
                            }
                            job.phase = phase.into();
                            changed = true;
                        }
                        Ok(Event::Progress(bytes, total)) => {
                            job.received = bytes;
                            job.total = total;
                            changed = true;
                        }
                        Ok(Event::InstallerDownload(path)) => {
                            if !job.installer_downloads.contains(&path) {
                                job.installer_downloads.push(path);
                            }
                        }
                        result => {
                            let result = match result {
                                Ok(Event::Done(result)) => result,
                                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                                    Err("Transfer interrupted".into())
                                }
                                _ => unreachable!(),
                            };
                            job.finished = true;
                            job.failed = result.is_err();
                            shared_skills_updated |= job.skill.is_some() && !job.failed;
                            if job.install.is_some() { completed_installs.push(job_index); }
                            job.phase = match result {
                                Ok(Some(profile)) => {
                                    if let Some(index) = job.install {
                                        activations.push((job_index, index, profile));
                                    }
                                    "Registering profile".into()
                                }
                                Ok(None) => {
                                    self.download_cleanup.get_or_insert_default().append(&mut job.installer_downloads);
                                    "Complete".into()
                                }
                                Err(error) => error,
                            };
                            logs.push(format!("{}: {}", job.request.label, catalog_status::phase_detail(&job.phase)));
                            job.rx = None;
                            changed = true;
                            break;
                        }
                    }
                }
            }
        }
        for (job_index, index, profile) in activations {
            let active = self.activate_version(index, profile);
            self.jobs[job_index].failed = !active;
            self.jobs[job_index].phase = if active {
                "Installed".into()
            } else {
                "Version prepared. Failed to register the profile.".into()
            };
            if active {
                self.download_cleanup.get_or_insert_default()
                    .append(&mut self.jobs[job_index].installer_downloads);
            }
        }
        if shared_skills_updated { self.sync_live_bridges(); }
        for job_index in completed_installs {
            let job = &self.jobs[job_index];
            let Some(index) = job.install else { continue; };
            let message = if job.failed {
                format!("[Launcher] ERROR: {}", catalog_status::phase_detail(&job.phase))
            } else {
                "[Launcher] Installation complete".into()
            };
            let _ = installer::append_install_log(&self.root, &self.entries[index].id, &message);
            if let Some(index) = completed_install_log(&self.jobs, job_index) {
                let name = format!("{}-install.log", self.entries[index].id);
                self.hide_log(&name);
            }
        }
        let preparation = self.preparing.as_ref().map(|(entry, rx)| rx.try_recv().map(|data| (*entry, data)));
        match preparation {
            Some(Ok((entry, (download, result)))) => {
                self.preparing = None;
                match result {
                    Ok(folder) => {
                        self.download_cleanup.get_or_insert_default().push(download);
                        self.toast("Version prepared. Select the executable to launch.");
                        self.log(format!("{}: version prepared", self.entries[entry].name));
                        self.use_version(entry, folder);
                    }
                    Err(error) => self.toast(format!("Preparation failed: {error}")),
                }
                changed = true;
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                self.preparing = None;
                self.toast("Preparation interrupted.");
                changed = true;
            }
            _ => {}
        }
        // Register completed profiles before admitting new installers. Keep all
        // config writes on this UI thread; workers only prepare private files.
        let downloads = self.root.join("Downloads");
        if self.blender_setup.is_none() && self.comfy_mcp_setup.is_none() && self.preparing.is_none() && self.ocr.task.is_none()
            && !self.jobs.iter().any(|job| job.rx.is_some()
                && (job.install.is_some() || job.request.path.starts_with(&downloads)))
            && let Some(downloads) = self.download_cleanup.take()
        {
            for path in downloads {
                if self.jobs.iter().any(|job| !job.finished && job.request.path == path) {
                    continue;
                }
                if let Err(error) = storage::remove_installer_download(&self.root, &path) {
                    logs.push(format!("Could not remove download {}: {error}", path.display()));
                }
            }
            if let Err(error) = storage::prune_empty_download_dirs(&self.root) {
                logs.push(format!("Could not clean up download folders: {error}"));
            }
        }
        let active = self.jobs.iter().filter(|j| j.rx.is_some())
            .map(|j| job_kind(j, &self.entries)).collect();
        let jobs = &self.jobs;
        let entries = &self.entries;
        let ready = if self.close_after_operation {
            Vec::new()
        } else {
            job_queue::take_ready(&mut self.pending, active, |i| {
                jobs.get(i).filter(|j| !j.finished && j.rx.is_none())
                    .map(|j| job_kind(j, entries))
            })
        };
        for i in ready {
            // These exclusive installs start after the queued prerequisites finish.
            if let Some(runtime) = self.jobs[i].install
                .and_then(|index| {
                    let id = &self.entries[index].id;
                    let pinokio = (id == "bolt-diy").then_some(catalog_view::PINOKIO_RUNTIME);
                    [pinokio, job_queue::agent_runtime(id)].into_iter().flatten()
                        .find(|runtime| !self.runtime_ready(runtime))
                })
            {
                let job = &mut self.jobs[i];
                job.finished = true;
                job.failed = true;
                let name = if runtime == catalog_view::PINOKIO_RUNTIME { "Pinokio" } else { "llama.cpp" };
                job.phase = format!("{name} is unavailable. Retry the installation.");
                let message = format!("{}: {}", job.request.label, job.phase);
                if let Some(index) = job.install {
                    let _ = installer::append_install_log(&self.root, &self.entries[index].id,
                        &format!("[Launcher] ERROR: {message}"));
                }
                logs.push(message);
                changed = true;
                continue;
            }
            let job = &mut self.jobs[i];
            job.rx = Some(if let Some(skill) = job.skill {
                skills::start_online(self.root.clone(), skill, job.request.cancel.clone())
            } else if let Some(index) = job.install {
                installer::start(self.root.clone(), self.entries[index].clone(), job.request.cancel.clone(),
                    (ocr::Variant::for_config(&self.config), !self.config.ocr_no_dspark))
            } else {
                storage::start(job.request.clone())
            });
            job.phase = "Connessione".into();
            changed = true;
        }
        for tab in &mut self.tabs {
            if tab.process.as_mut().is_some_and(|p| !p.running()) {
                let exit_code = tab.process.as_ref().and_then(|p| p.exit_code());
                if let Some(code) = exit_code {
                    use std::io::Write;
                    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(self.root.join("Logs").join(format!("{}.log", tab.id))) {
                        let _ = writeln!(file, "\n[Launcher] Processo terminato: codice {code}.");
                    }
                }
                tab.process = None;
                if let Some(ready) = &mut tab.ocr_ready {
                    *ready = false;
                    if let Some(task) = &self.ocr.task {
                        task.cancel.store(true, Ordering::Relaxed);
                    }
                }
                tab.bolt_bridge = None;
                tab.health = None;
                tab.health_url = None;
                tab.dsh_deadline = None;
                tab.cpu_load = None;
                tab.ram = None;
                if let Some(browser) = tab.browser.take() {
                    workspace::close_browser(&browser);
                }
                tab.status = match exit_code {
                    Some(101) if tab.id == "llm-wiki" => "LLM Wiki: startup error (101). See Logs/llm-wiki.log.".into(),
                    Some(code) => format!("Process exited with code {code}. See Logs."),
                    None => "Process exited. See Logs.".into(),
                };
                logs.push(format!("{}: process exited", tab.title));
                changed = true;
            }
            if let Some(deadline) = tab.dsh_deadline {
                if let Some(url) = tab.process.as_ref().and_then(|p| p.dsh_ready_url()) {
                    tab.dsh_deadline = None;
                    let browser_dir = self.root.join("WebView2").join(&tab.id);
                    match storage::managed_dir(&self.root, &browser_dir) {
                        Ok(()) => {
                            tab.status = "Opening web tab…".into();
                            tab.browser = Some(workspace::create_browser(self.hwnd, &browser_dir,
                                &self.root.join("Downloads"), &url));
                        }
                        Err(error) => { tab.status = error.to_string(); logs.push(format!("{}: {error}", tab.title)); }
                    }
                    changed = true;
                } else if Instant::now() >= deadline {
                    tab.dsh_deadline = None;
                    tab.status = "DSH did not report a startup URL. See Logs and reopen the tab.".into();
                    logs.push(format!("{}: web startup timed out", tab.title));
                    changed = true;
                }
            }
            if let Some(result) = tab.health.as_ref().and_then(|rx| rx.try_recv().ok()) {
                tab.health = None;
                tab.next_probe = Instant::now() + Duration::from_secs(5);
                match result {
                    Ok(_) if tab.ocr_ready.is_some() => {
                        tab.ocr_ready = Some(true);
                        tab.status = "OCR engine ready".into();
                    }
                    Ok(n8n_needs_owner) if tab.browser.is_none() => {
                        tab.status = "Opening web tab…".into();
                        let browser_dir = self.root.join("WebView2").join(&tab.id);
                        let url = if n8n_needs_owner { "http://127.0.0.1:5678/setup" } else { &tab.endpoint };
                        match storage::managed_dir(&self.root, &browser_dir) {
                            Ok(()) => {
                                tab.browser = Some(workspace::create_browser_configured(
                                    self.hwnd,
                                    &browser_dir,
                                    &self.root.join("Downloads"),
                                    url,
                                    tab.bolt_bridge.as_ref().filter(|_|tab.id=="bolt-diy").map(|b|b.script()),
                                ));
                            }
                            Err(error) => {
                                tab.health_url = None;
                                tab.status = error.to_string();
                                logs.push(format!("{}: {error}", tab.title));
                            }
                        }
                    }
                    Ok(_) => {
                        if tab
                            .browser
                            .as_ref()
                            .is_some_and(|browser| matches!(&*browser.borrow(), Some(Ok(_))))
                        {
                            tab.status = "Endpoint reachable".into();
                        }
                    }
                    Err(error) => {
                        if let Some(ready) = &mut tab.ocr_ready {
                            *ready = false;
                        }
                        if tab.status != error {
                            logs.push(format!("{}: {error}", tab.title));
                        }
                        tab.status = error;
                    }
                }
                changed = true;
            }
            if tab.health.is_none()
                && Instant::now() >= tab.next_probe
                && let Some(url) = &tab.health_url
            {
                let n8n_start = tab.id == "n8n" && tab.bolt_bridge.is_some() && tab.browser.is_none();
                tab.health = Some(workspace::check(url.clone(), String::new(), 1, n8n_start));
            }
            if let Some(browser) = &tab.browser {
                if tab.status == "Opening web tab…" {
                    if let Some(result) = &*browser.borrow() {
                        tab.status = match result {
                            Ok(_) => "WebView2".into(),
                            Err(error) => error.clone(),
                        };
                        changed = true;
                    }
                }
            }
            if let Some(mut pending) = tab.pending_workflow.take() {
                let mut keep = true;
                if Instant::now() >= pending.deadline {
                    logs.push(format!("{}: the editor is not ready. Open the workflow from the ComfyUI list.", tab.title));
                    keep = false;
                } else if let Some(rx) = &pending.result {
                    match rx.try_recv() {
                        Ok(Ok(true)) => { logs.push(format!("{}: requested the editor to open the workflow.", tab.title)); keep = false; }
                        Ok(Ok(false)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => { pending.result = None; }
                        Ok(Err(error)) => { logs.push(format!("{}: {error}",tab.title)); keep = false; }
                        Err(std::sync::mpsc::TryRecvError::Empty) => (),
                    }
                } else if Instant::now() >= pending.next_try && let Some(browser) = &tab.browser {
                    pending.next_try = Instant::now() + Duration::from_secs(1);
                    let (_,name) = storage::WORKFLOWS[pending.index];
                    let path = self.root.join("Config/Workflows").join(name);
                    match workspace::open_comfy_workflow(browser, &tab.endpoint, &path) {
                        Ok(result) => pending.result = result,
                        Err(error) => { logs.push(format!("{}: {error}",tab.title)); keep = false; }
                    }
                }
                if keep { tab.pending_workflow = Some(pending); } else { changed = true; }
            }

        }
        for log in logs {
            self.log(log);
        }
        if let Some(result) = self.check.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.check = None;
            let message=result.unwrap_or_else(|err| err);
            if message.starts_with("Release upstream") || message.starts_with("MCP ") { self.log(message.clone()); }
            self.toast(message);
            changed = true;
        }
        if let Some(gpu) = self.nvidia.as_ref().and_then(|rx| rx.try_recv().ok()) {
            if self.gpu.is_none() {
                self.log(gpu.summary.replace('\n', " · "));
                for diagnostic in monitor::driver_requirements(&gpu, &self.config) {
                    self.log(diagnostic);
                }
            }
            self.gpu = Some(gpu);
            self.nvidia = None;
            changed = true;
        }
        let gpu_interval = 5;
        if self.last_gpu.elapsed() > Duration::from_secs(gpu_interval)
            && self.nvidia.is_none()
        {
            self.nvidia = Some(monitor::gpu());
            self.last_gpu = Instant::now();
        }
        if self.last_cpu.elapsed() > Duration::from_secs(1) {
            let current = monitor::cpu();
            let system_delta = current
                .zip(self.cpu)
                .map(|((_, total), (_, previous))| total.saturating_sub(previous))
                .filter(|&delta| delta != 0);
            for tab in &mut self.tabs {
                if let Some(process) = &tab.process {
                    let (cpu, ram) = monitor::process(process.handle());
                    tab.cpu_load = cpu.zip(tab.last_cpu).zip(system_delta).map(
                        |((ticks, previous), total)| {
                            ticks.saturating_sub(previous).min(total) as f32 / total as f32
                        },
                    );
                    tab.last_cpu = cpu;
                    tab.ram = ram;
                }
            }
            self.cpu_load = self.cpu.zip(current)
                .and_then(|(old, new)| monitor::cpu_fraction(old, new));
            self.cpu = current;
            self.last_cpu = Instant::now();
            changed = true; // Hardware footer is visible on every page and tab.
        }
        let closed: Vec<_> = self.closing_logs.iter().filter(|name|
            self.live_log_job(name).is_none() && !self.delegate_cancel.as_ref().is_some_and(|(log,_)| name.as_str()==*log)
        ).cloned().collect();
        for name in closed {
            self.closing_logs.retain(|item| item != &name);
            self.hide_log(&name);
            changed = true;
        }
        changed || self.installation_indicator_active() || self.log_open() || self.selected.is_some_and(|i| {
            self.tabs[i].terminal && !self.tabs[i].embedded_terminal
        })
    }
}

fn use_app<T>(f: impl FnOnce(&mut App) -> T) -> Option<T> {
    APP.with(|app| {
        app.try_borrow_mut()
            .ok()
            .and_then(|mut app| app.as_mut().map(f))
    })
}

unsafe fn make_field(hwnd: HWND, id: u16, password: bool) -> HWND {
    unsafe {
        CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            null(),
            WS_CHILD
                | WS_TABSTOP
                | ES_AUTOHSCROLL as u32
                | if password { ES_PASSWORD as u32 } else { 0 },
            0,
            0,
            0,
            0,
            hwnd,
            id as usize as _,
            GetModuleHandleW(null()),
            null(),
        )
    }
}
unsafe fn get_text(hwnd: HWND) -> String {
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(hwnd).max(0) as usize + 1];
        let len = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..len.max(0) as usize])
    }
}
unsafe fn set_text(hwnd: HWND, text: &str) {
    unsafe {
        SetWindowTextW(hwnd, wide(text).as_ptr());
    }
}

fn read_tail(path: &Path, max: u64) -> String {
    let bytes = (|| -> std::io::Result<Vec<u8>> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        file.seek(SeekFrom::Start(len.saturating_sub(max)))?;
        let mut bytes = Vec::new();
        file.take(max).read_to_end(&mut bytes)?;
        Ok(bytes)
    })()
    .unwrap_or_default();
    String::from_utf8_lossy(&bytes).replace('\0', "")
}

fn copy_unicode(hwnd: HWND, text: &str) -> bool {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    let units: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let bytes = units.len()*std::mem::size_of::<u16>();
        let mem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if mem.is_null() { return false; }
        let ptr = GlobalLock(mem) as *mut u16;
        if ptr.is_null() { GlobalFree(mem); return false; }
        std::ptr::copy_nonoverlapping(units.as_ptr(),ptr,units.len());
        GlobalUnlock(mem);
        if OpenClipboard(hwnd) == 0 { GlobalFree(mem); return false; }
        // CF_UNICODETEXT = 13. Ownership transfers only after a successful call.
        let ok = EmptyClipboard()!=0 && !SetClipboardData(13,mem).is_null();
        CloseClipboard();
        if !ok {GlobalFree(mem);}
        ok
    }
}

fn clipboard_unicode(hwnd: HWND) -> Option<String> {
    use windows_sys::Win32::System::{DataExchange::*, Memory::*};
    unsafe {
        if OpenClipboard(hwnd) == 0 { return None; }
        let result = (|| {
            let memory = GetClipboardData(13);
            if memory.is_null() { return None; }
            let length = GlobalSize(memory).checked_div(2)?.min(8193);
            let data = GlobalLock(memory).cast::<u16>();
            if data.is_null() { return None; }
            let slice = std::slice::from_raw_parts(data, length);
            let value = slice.iter().position(|&part| part == 0)
                .and_then(|end| String::from_utf16(&slice[..end]).ok());
            GlobalUnlock(memory);
            value
        })();
        CloseClipboard();
        result
    }
}

fn open_shell(hwnd: HWND, value: impl AsRef<std::ffi::OsStr>) -> bool {
    unsafe {
        ShellExecuteW(
            hwnd,
            wide("open").as_ptr(),
            wide(value).as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        ) as isize
            > 32
    }
}

fn blender_folder_picker(hwnd: HWND) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Shell::{BROWSEINFOW, SHBrowseForFolderW, SHGetPathFromIDListW, BIF_RETURNONLYFSDIRS, BIF_NEWDIALOGSTYLE};
    let title=wide("Select the Blender installation folder (blender.exe)");
    let mut display_name=[0u16;260];
    let mut path=[0u16;260];
    unsafe {
        let mut info:BROWSEINFOW=std::mem::zeroed();
        info.hwndOwner=hwnd;
        info.pszDisplayName=display_name.as_mut_ptr();
        info.lpszTitle=title.as_ptr();
        info.ulFlags=(BIF_RETURNONLYFSDIRS|BIF_NEWDIALOGSTYLE) as u32;
        let pidl=SHBrowseForFolderW(&mut info);
        if pidl.is_null(){return None;}
        let ok=SHGetPathFromIDListW(pidl,path.as_mut_ptr())!=0;
        CoTaskMemFree(pidl.cast());
        if !ok{return None;}
        let end=path.iter().position(|&c|c==0)?;
        Some(std::ffi::OsString::from_wide(&path[..end]).into())
    }
}

fn file_picker(hwnd: HWND, filter: &str) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut filename = vec![0; 32768];
    let filter = wide(filter);
    unsafe {
        let mut dialog = OPENFILENAMEW::default();
        dialog.lStructSize = size_of::<OPENFILENAMEW>() as u32;
        dialog.hwndOwner = hwnd;
        dialog.lpstrFilter = filter.as_ptr();
        dialog.lpstrFile = filename.as_mut_ptr();
        dialog.nMaxFile = filename.len() as u32;
        dialog.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR | OFN_EXPLORER;
        if GetOpenFileNameW(&mut dialog) == 0 {
            return None;
        }
        let end = filename.iter().position(|&c| c == 0)?;
        Some(std::ffi::OsString::from_wide(&filename[..end]).into())
    }
}

impl App {
    fn activate_version(&mut self, index: usize, profile: Profile) -> bool {
        let entry = &self.entries[index];
        let label = entry.name.clone();
        if self.tabs.iter().any(|t| t.id == entry.id || (matches!(entry.id.as_str(), "browser-use" | "rea" | "llm-wiki") && skills::is_shared_client(&t.id))) || (entry.id == "llama-cpp-cuda-dflash2" && self.router_in_use()) {
            self.toast("Version prepared. Close the application before activating it."); return false;
        }
        let mut next = self.config.clone();
        next.profiles.insert(entry.id.clone(), profile);
        if self.save(next, false) {
            self.toast(format!("{label} is ready. Click Open on its card."));
            self.log(format!("{label}: version installed and activated"));
            true
        } else {
            self.log(format!(
                "{label}: version installed but activation failed"
            ));
            false
        }
    }

    fn use_version(&mut self, entry: usize, folder: PathBuf) {
        if self.skill_busy() {self.toast("An agent operation is in progress.");return;}
        if let Ok(profile) = installer::installed_profile(&folder) {
            match installer::validate_install(&self.root, &folder, &profile) {
                Ok(()) => {
                    self.activate_version(entry, profile);
                }
                Err(error) => self.toast(error.to_string()),
            }
            return;
        }
        self.edit_profile(Some(entry));
        let candidate = match self.entries[entry].id.as_str() {
            "atomic-agent" => find_executable(&folder, |name| {
                matches!(name, "atomic-agent.exe" | "atomic.exe")
            }),
            "llama-cpp-cuda-dflash2" => find_executable(&folder, |name| name == "llama-server.exe"),
            "llm-wiki" => find_executable(&folder, |name| {
                name.starts_with("llm") && name.ends_with(".exe")
            }),
            _ => None,
        };
        let display = |p: &Path| {
            p.strip_prefix(&self.root)
                .unwrap_or(p)
                .to_string_lossy()
                .into_owned()
        };
        unsafe {
            set_text(self.fields[3], &display(&folder));
            if let Some(exe) = candidate {
                set_text(self.fields[1], &display(&exe));
                if let Some(parent) = exe.parent() {
                    set_text(self.fields[3], &display(parent));
                }
            }
        }
    }

    fn catalog_mcp(&mut self,index:usize){
        let id=self.entries[index].id.clone();
        match id.as_str(){
            "rea"=>{self.act(Action::LinkAgent(0));return;},
            "llm-wiki"=>{self.act(Action::LinkAgent(1));return;},
            "remotion"=>{self.act(Action::LinkAgent(2));return;},
            additional_mcp::N8N=>{
                if additional_mcp::has_n8n_token(&self.root) || self.config.link_n8n {
                    self.act(Action::LinkAgent(4));
                } else { self.detail(index); }
                return;
            },
            additional_mcp::COMFY=>{self.act(Action::LinkAgent(5));return;},
            additional_mcp::BROWSER=>{self.act(Action::LinkAgent(6));return;},
            _=>{}
        }
        if !self.mcp_edit_allowed(){return;}
        let names=external_mcp::card_servers(&self.config,&id);
        if names.is_empty(){self.detail(index);return;}
        let on=names.iter().any(|n|self.config.external_mcp[n].enabled);
        let mut next=self.config.clone();
        if !on {
            for name in &names {
                if let Err(e)=external_mcp::validate(name,&next.external_mcp[name]){self.toast(e);return;}
            }
            let prompt=format!("Authorize the MCP servers in connected apps?\n{}\nThese servers can access projects with your user permissions. Close any agents running outside the launcher too.",names.join(", "));
            if unsafe{MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("Enable MCP").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
        }
        for name in names {if let Some(spec)=next.external_mcp.get_mut(&name){spec.enabled=!on;}}
        if self.save(next,false){self.toast("MCP updated.");}
    }

    // The card action is shared by app, model pack, workflow and skill cards.
    // Only paths owned by the catalog are detached; manual external apps are never erased.
    fn catalog_uninstall(&mut self,item:catalog_view::Item){
        if !self.writable() || !self.catalog_item_installed(item){return;}
        if self.skill_busy() || self.ocr.task.is_some() || self.comfy_mcp_setup.is_some()
            || self.jobs.iter().any(|j|!j.finished) || !self.tabs.is_empty()
            || self.cloud_agent_sessions.iter().any(Option::is_some) {
            self.toast("Close the applications and wait for active operations to finish before uninstalling.");return;
        }
        let mut next=self.config.clone();
        let mut paths=Vec::<PathBuf>::new();
        let mut skill_paths=Vec::<PathBuf>::new();
        let mut external=false;
        let mut managed_app=false;
        let label=match item {
            catalog_view::Item::Entry(i)=>{
                let e=self.entries[i].clone();
                let names=external_mcp::card_servers(&next,&e.id);
                if matches!(e.id.as_str(),"blender-mcp"|"unreal-mcp"|"artcraft-suite"){
                    external=true;
                    for name in names {next.external_mcp.remove(&name);}
                }else{
                    if let Some(skill)=skills::find(&e.id){
                        match skills::uninstall_paths(&self.root,skill){Ok(p)=>{skill_paths=p;paths.extend(skill_paths.iter().cloned());},Err(err)=>{self.toast(err);return;}}
                    }
                    if let Some(profile)=next.profiles.remove(&e.id){
                        if profile.managed {
                            managed_app=true;
                            paths.push(self.root.join("Apps").join(&e.id).join("Versions"));
                            if let Some(runtime)=node_runtime::unused_runtime(&self.root,&next.profiles,&e.id){
                                if runtime.is_dir(){paths.push(runtime);}
                            }
                        }else{external=true;}
                    }
                    if e.id=="browser-use" && installer::browser_cli(&self.root).is_some() && !managed_app{
                        paths.push(self.root.join("Apps/browser-use/Versions"));managed_app=true;
                    }
                    if e.id=="rea" {next.link_rea=false;next.agent_links_configured=true;}
                    if e.id=="llm-wiki" {next.link_wiki=false;next.agent_links_configured=true;}
                    if e.id=="remotion" {next.link_remotion=false;next.agent_links_configured=true;}
                    if e.id==additional_mcp::N8N {next.link_n8n=false;}
                    if e.id==additional_mcp::COMFY {next.link_comfy=false;}
                    if e.id==additional_mcp::BROWSER {next.link_browser_use=false;}
                    // File-only cards own the payload directly.
                    if !managed_app && !external && skills::find(&e.id).is_none(){
                        paths.extend(e.files.iter().filter_map(|f|storage::destination(&self.root,&e,f)));
                    }
                }
                e.name
            },
            catalog_view::Item::Pack(p)=>{
                paths.extend(catalog_view::pack_files(&self.entries,p).into_iter().filter_map(|(i,f)|storage::destination(&self.root,&self.entries[i],&self.entries[i].files[f])));
                catalog_view::PACKS[p].name.to_owned()
            }
        };
        let prompt=if external {format!("Remove {label} from the launcher? This removes the integration and preserves external programs and projects.")}
            else {format!("Uninstall {label}? This removes the installed files and preserves personal settings, projects, outputs, and models from other cards.")};
        if unsafe{MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("Uninstall").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
        paths.sort();paths.dedup();
        let mut existing=Vec::new();
        for path in paths {match skills::checked(&self.root,&path){Ok(true)=>existing.push(path),Ok(false)=>{},Err(e)=>{self.toast(e);return;}}}
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
        let stage=self.root.join("Temp").join(format!("catalog-uninstall-{}-{stamp}",std::process::id()));
        if let Err(e)=storage::managed_dir(&self.root,&stage){self.toast(e.to_string());return;}
        let mut moved=Vec::<(PathBuf,PathBuf)>::new();
        let mut error=None;
        for (i,path) in existing.into_iter().enumerate(){
            let dest=stage.join(i.to_string());
            match fs::rename(&path,&dest){Ok(())=>moved.push((path,dest)),Err(e)=>{error=Some(e.to_string());break;}}
        }
        if error.is_none() && !self.save(next,false){error=Some("Could not save".into());}
        if let Some(e)=error{
            let mut restored=true;
            for (src,dst) in moved.into_iter().rev(){if fs::rename(dst,src).is_err(){restored=false;}}
            if restored {let _=fs::remove_dir(&stage);}
            self.toast(if restored{format!("Uninstall cancelled: {e}")}else{format!("Restore incomplete: {}",stage.display())});return;
        }
        // Keep managed skill copies in a recoverable backup: users may have added notes.
        if !skill_paths.is_empty(){
            let backup=self.root.join("Backups/Skills").join(format!("uninstall-{stamp}"));
            let result=(||->Result<(),String>{
                storage::managed_dir(&self.root,&backup).map_err(|e|e.to_string())?;
                for (src,dst) in &moved {
                    if !skill_paths.contains(src){continue;}
                    let relative=src.strip_prefix(&self.root).map_err(|e|e.to_string())?;
                    let target=backup.join(relative);
                    storage::managed_dir(&self.root,target.parent().ok_or("Invalid backup path")?).map_err(|e|e.to_string())?;
                    fs::rename(dst,&target).map_err(|e|e.to_string())?;
                }
                Ok(())
            })();
            if let Err(e)=result{
                self.log(format!("Skills backup incomplete: {e}. Files kept in {} and {}.",stage.display(),backup.display()));
                self.toast(format!("Uninstalled. Partial backup kept in {}.",stage.display()));return;
            }
        }
        let log=self.root.join("Logs/launcher.log");
        std::thread::spawn(move||{if let Err(e)=installer::clean_detached(&stage){if let Ok(mut f)=OpenOptions::new().append(true).create(true).open(log){let _=writeln!(f,"Uninstall cleanup incomplete in {}: {e}",stage.display());}}});
        self.refresh_models();
        self.log(format!("{label}: uninstalled from the catalog"));
        self.toast(format!("{label} uninstalled. Personal data was kept."));
    }

    fn uninstall(&mut self, index: usize) {
        if self.skill_busy() {self.toast("An agent operation is in progress.");return;}
        if !self.writable() {
            return;
        }
        let entry = &self.entries[index];
        let id = entry.id.clone();
        let label = entry.name.clone();
        if !self.config.profiles.get(&id).is_some_and(|p| p.managed) {
            return;
        }
        if id == job_queue::LLAMA_RUNTIME && (skills::AGENTS.iter().any(|agent| self.runtime_pending(agent)) || self.runtime_pending("llm-wiki") || self.runtime_pending("bolt-diy") || self.runtime_pending("n8n")) {
            self.toast("Wait for the agent installations to finish before uninstalling llama.cpp.");
            return;
        }
        if self.tabs.iter().any(|tab| tab.id == id || (matches!(id.as_str(), "browser-use" | "rea" | "llm-wiki") && skills::is_shared_client(&tab.id)))
            || (id == ocr::ID && self.ocr.task.is_some())
            || (matches!(id.as_str(), additional_mcp::COMFY | "comfyui-portable") && self.comfy_mcp_setup.is_some())
            || (id == "llama-cpp-cuda-dflash2" && self.router_in_use())
            || self
                .jobs
                .iter()
                .any(|job| job.install == Some(index) && !job.finished)
        {
            self.toast("Close the application and wait for the installation to finish.");
            return;
        }
        let confirm = unsafe {
            MessageBoxW(
                self.hwnd,
                wide(format!(
                    "Uninstall all versions of {label}? Settings, models, caches, and logs will be kept."
                )).as_ptr(),
                wide("Uninstall").as_ptr(),
                MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION,
            )
        };
        if confirm != IDYES {
            return;
        }
        let previous = self.config.clone();
        let mut next = previous.clone();
        next.profiles.remove(&id);
        let shared_runtime=node_runtime::unused_runtime(&self.root,&next.profiles,&id)
            .filter(|path|path.is_dir());
        if id=="rea" {next.link_rea=false;next.agent_links_configured=true;}
        if id=="llm-wiki" {next.link_wiki=false;next.agent_links_configured=true;}
        if id=="remotion" {next.link_remotion=false;next.agent_links_configured=true;}
        if id==additional_mcp::N8N {next.link_n8n=false;}
        if id==additional_mcp::COMFY {next.link_comfy=false;}
        if !self.save(next, false) {
            return;
        }
        let detached_result=match shared_runtime.as_deref(){
            Some(runtime)=>installer::detach_app_and_runtime(&self.root,&id,runtime),
            None=>installer::detach_versions(&self.root,&id),
        };
        match detached_result {
            Ok(detached) => {
                let log = self.root.join("Logs/launcher.log");
                self.toast(format!("{label} uninstalled. Personal data was kept."));
                self.log(format!("{label}: installed versions removed"));
                std::thread::spawn(move || {
                    if let Err(error) = installer::clean_detached(&detached)
                        && let Ok(mut file) = OpenOptions::new().append(true).create(true).open(log)
                    {
                        let _ = writeln!(
                            file,
                            "{}: cleanup incomplete in {}: {error}",
                            label,
                            detached.display()
                        );
                    }
                });
            }
            Err(error) => {
                let restored = self.save(previous, false);
                let message = if restored {
                    format!("Could not uninstall: {error}")
                } else {
                    format!(
                        "Uninstall failed: {error}. Reactivate the version from its card."
                    )
                };
                self.log(&message);
                self.toast(message);
            }
        }
    }

    fn open_launcher_artwork(&mut self) {
        use base64::{Engine, engine::general_purpose::STANDARD};

        const ID: &str = "launcher-artwork";
        if let Some(index) = self.tabs.iter().position(|tab| tab.id == ID) {
            self.select_tab(index);
            return;
        }
        let profile = self.root.join("WebView2").join(ID);
        if let Err(error) = storage::managed_dir(&self.root, &profile) {
            self.toast(format!("Could not open the image: {error}"));
            return;
        }
        let image = STANDARD.encode(include_bytes!("../../../assets/PeartoLauncher.webp"));
        let html = format!(concat!(
            "<!doctype html><html lang='en'><head><meta charset='utf-8'>",
            "<meta name='viewport' content='width=device-width, initial-scale=1'>",
            "<meta http-equiv='Content-Security-Policy' content=\"default-src 'none'; img-src data:; style-src 'unsafe-inline'\">",
            "<title>PeartoLauncher</title><style>",
            "body{{margin:0;background:#101010}}",
            "img{{display:block;width:100vw;height:100vh;object-fit:contain}}",
            "</style></head><body><img alt='PeartoLauncher' src='data:image/webp;base64,{}'></body></html>"
        ), image);
        let browser = workspace::create_browser_html(self.hwnd, &profile, &self.root.join("Downloads"), &html);
        self.tabs.push(Tab {
            id: ID.into(),
            title: TITLE.into(),
            endpoint: String::new(),
            health: None,
            health_url: None,
            next_probe: Instant::now(),
            browser: Some(browser),
            ocr_ready: None,
            pending_workflow: None,
            bolt_bridge: None,
            dsh_deadline: None,
            process: None,
            terminal: false,
            embedded_terminal: false,
            status: "Opening web tab…".into(),
            last_cpu: None,
            cpu_load: None,
            ram: None,
        });
        self.select_tab(self.tabs.len() - 1);
    }
    fn choose_option(&self, items: impl IntoIterator<Item = (String, bool)>) -> Option<usize> {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() { return None; }
            for (index, (label, selected)) in items.into_iter().enumerate() {
                let flags = MF_STRING | if selected { MF_CHECKED } else { MF_UNCHECKED };
                if AppendMenuW(menu, flags, index + 1, wide(&label.replace('&', "&&")).as_ptr()) == 0 {
                    DestroyMenu(menu);
                    return None;
                }
            }
            let mut point = POINT::default();
            if let Some(hit) = self.focus.and_then(|i| self.hits.get(i)) {
                point.x = hit.bounds.right;
                point.y = hit.bounds.bottom;
                ClientToScreen(self.hwnd, &mut point);
            } else {
                GetCursorPos(&mut point);
            }
            let selected = TrackPopupMenu(menu, TPM_RIGHTALIGN | TPM_RETURNCMD | TPM_NONOTIFY,
                point.x, point.y, 0, self.hwnd, null()) as usize;
            DestroyMenu(menu);
            selected.checked_sub(1)
        }
    }

    fn choose_model(&self, models: &[String], current: &str) -> Option<String> {
        let index = self.choose_option(models.iter().map(|model| (model.clone(), model == current)))?;
        models.get(index).cloned()
    }

    fn act(&mut self, action: Action) {
        self.message.clear();
        match action {
            Action::McpN8nToken => {
                if !self.mcp_edit_allowed() { return; }
                let Some(token) = clipboard_unicode(self.hwnd) else {
                    self.toast("Copy the n8n MCP token to the clipboard and try again.");
                    return;
                };
                match additional_mcp::save_n8n_token(&self.root, &token) {
                    Ok(()) => self.toast("n8n token connected. You can turn on MCP from the catalog."),
                    Err(error) => self.toast(error),
                }
            }
            Action::OpenLauncherArtwork => self.open_launcher_artwork(),
            Action::OcrPick => {
                if self.ocr.task.is_none()
                    && let Some(path) = file_picker(self.hwnd, "PDF e immagini\0*.pdf;*.png;*.jpg;*.jpeg\0\0")
                {
                    self.ocr.input = Some(path);
                    self.ocr.result = None;
                    self.ocr.status.clear();
                }
            }
            Action::OcrConvert => {
                if !self.writable() || self.ocr.task.is_some()
                    || !self.selected.and_then(|i| self.tabs[i].ocr_ready).unwrap_or(false) { return; }
                if let Some(input) = self.ocr.input.clone()
                    && let Some(entry) = self.entries.iter().find(|entry| entry.id == ocr::ID).cloned()
                {
                    match ocr::start(self.root.clone(), entry, input) {
                        Ok(task) => {
                            self.ocr.task = Some(task);
                            self.ocr.result = None;
                            self.ocr.status = "Preparing the document…".into();
                            self.show_log(ocr::LOG);
                        }
                        Err(error) => self.ocr.status = error.to_string(),
                    }
                }
            }
            Action::OcrCancel => self.cancel_ocr(),
            choice @ (Action::OcrModel | Action::OcrAcceleration) => {
                if !self.writable() || self.ocr_install_pending() { return; }
                let variant = ocr::Variant::for_config(&self.config);
                let mut next = self.config.clone();
                if matches!(choice, Action::OcrModel) {
                    let Some(i) = self.choose_option(ocr::VARIANTS.iter()
                        .map(|item| (item.name.to_owned(), item.name == variant.name))) else { return; };
                    next.ocr_variant = ocr::VARIANTS[i].name.into();
                } else {
                    let Some(i) = self.choose_option([
                        ("DSpark".into(), !next.ocr_no_dspark),
                        ("Standard".into(), next.ocr_no_dspark),
                    ]) else { return; };
                    next.ocr_no_dspark = i == 1;
                }
                if self.save(next, false) && self.tabs.iter().any(|tab| tab.id == ocr::ID) {
                    self.toast("Reopen MiniCPM-OCR to apply your selection.");
                }
            }
            Action::SetupArtcraft(index) => self.open_detail(index),
            Action::Page(i) => self.page(i),
            Action::SettingsScroll(delta) => {
                self.settings_scroll = self.settings_scroll.saturating_add(delta).clamp(0, self.settings_max);
                self.focus = None;
            },
            Action::CatalogZoom(steps) => self.zoom_catalog(steps),
            Action::Home => self.page(self.page),
            Action::ToggleSidebar => {
                self.sidebar_hidden = !self.sidebar_hidden;
                self.focus = None;
                self.list_drag = None;
                self.catalog_drag = None;
            },
            Action::Filter(i) => {
                // Installed resources can be searched without leaving the filter.
                if !matches!(FILTERS[i],catalog_view::INSTALLED_FILTER) && !self.query.is_empty() {
                    self.query.clear();
                    unsafe { set_text(self.search, ""); }
                }
                self.filter = i;
                self.offset = 0;
            }
            Action::Select(i) => self.detail(i),
            Action::Search => unsafe {
                SetFocus(self.search);
            },
            Action::CatalogScroll(delta) => {
                self.offset = self.offset.saturating_add(delta).clamp(0, self.catalog_max);
                self.focus = None;
            }
            Action::DetailScroll(delta) => {
                self.detail_scroll = self.detail_scroll.saturating_add(delta).clamp(0, self.detail_max);
                self.focus = None;
            }
            Action::CatalogPack(p) => {
                self.detail_scroll = 0;
                self.reset_fields();
                self.view = Some(View::CatalogPack(p));
                self.list_offset = 0;
            }
            source @ (Action::Source(_) | Action::PackSource(_) | Action::FileSource(..)) => {
                let url = match source {
                    Action::Source(i) => web_url(catalog_view::card_source(&self.entries[i])),
                    Action::PackSource(p) => web_url(catalog_view::PACKS[p].source),
                    Action::FileSource(i, f) => {
                        let entry = &self.entries[i];
                        web_url(&catalog_view::file_source(entry, &entry.files[f]))
                    }
                    _ => unreachable!(),
                };
                if let Some(url) = url {
                    if !open_shell(self.hwnd, url.as_str()) {
                        self.toast("Could not open the source page.");
                    }
                }
            }
            Action::Queue(i, only) => self.queue(i, only),
            Action::QueuePack(p) => self.queue_pack(p),
            Action::Install(i) => self.queue_install(i),
            Action::Uninstall(i) => self.uninstall(i),
            Action::CatalogUninstall(item) => self.catalog_uninstall(item),
            Action::CatalogMcp(i) => self.catalog_mcp(i),
            Action::LlmContext(pack, context) => {
                if self.router_in_use() { self.toast("Close the agents before changing the context window."); }
                else if pack < 3 && catalog_view::LLM_CONTEXTS.contains(&context) {
                    let mut next = self.config.clone(); next.llm_contexts[pack] = context; self.save(next,false);
                }
            }
            Action::LogFile(file) => {
                if self.page != 2 || self.selected.is_some() || self.view.is_some() {
                    self.page(2);
                }
                if let Some(name) = &file { self.hidden_logs.retain(|item| item != name); }
                self.log_file = file;
                self.log_selection = None;
                self.list_offset = 0;
            }
            Action::CloseLog(name) => self.close_log(&name),
            Action::CopyLog(name) => self.copy_full_log(&name),
            Action::LogSources(delta) => {
                self.log_sources_offset = self.log_sources_offset.saturating_add_signed(delta as isize).min(self.log_sources_max);
            }
            Action::OpenFolder(path) | Action::OpenFile(path) => {
                if !path.exists() || !open_shell(self.hwnd, path.as_os_str()) {
                    self.toast("The path is unavailable.");
                }
            }
            Action::SkillUpdate(skill) => self.queue_skill(skill),
            Action::SkillToggle(skill, enable) => {
                if !self.writable() || self.skill_busy() { return; }
                if self.shared_configuration_in_use() {
                    self.toast("Close any open agents before changing skills.");
                    return;
                }
                let root = self.root.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let result = (if enable { skills::enable(&root, skill) } else { skills::disable(&root, skill) }).map(|_| {
                        format!("{}: {} for compatible apps.", skill.name,
                            if enable { "enabled" } else { "disabled" })
                    });
                    let _ = tx.send(result);
                });
                self.skill_rx = Some(rx);
                self.toast(format!("{}: operation in progress…", skill.name));
            }
            Action::McpDocs(kind) => {
                let url=match kind{0=>external_mcp::BLENDER_SOURCE,1=>external_mcp::UNREAL_SOURCE,_=>external_mcp::ARTCRAFT_SOURCE};
                if !open_shell(self.hwnd,url){self.toast("Could not open the documentation.");}
            }
            Action::McpImport => {
                if !self.mcp_edit_allowed(){return;}
                if let Some(path)=file_picker(self.hwnd,"JSON MCP\0*.json\0\0"){
                    match external_mcp::import(&path){Ok(rows)=>{self.register_external_mcp(rows);},Err(e)=>self.toast(e)}
                }
            }
            Action::McpAddUnreal => {
                if !self.mcp_edit_allowed() { return; }
                let prompt = "Yes: use the default editor endpoint (127.0.0.1:8000).\nNo: import the .mcp.json file generated by the editor. It can use a different port.";
                let choice = unsafe {
                    MessageBoxW(self.hwnd, wide(prompt).as_ptr(), wide("Unreal MCP endpoint").as_ptr(),
                        MB_YESNOCANCEL | MB_DEFBUTTON3 | MB_ICONQUESTION)
                };
                let spec = match choice {
                    IDYES => external_mcp::unreal(),
                    IDNO => {
                        let Some(path) = file_picker(self.hwnd, "JSON Unreal MCP\0*.json\0\0") else { return; };
                        match external_mcp::import_unreal(&path) {
                            Ok(spec) => spec,
                            Err(error) => { self.toast(error); return; }
                        }
                    }
                    _ => return,
                };
                self.register_external_mcp(std::iter::once(("unreal-mcp".to_owned(), spec)).collect());
            }
            Action::McpCli(artcraft) => {
                if !self.mcp_edit_allowed(){return;}
                if let Some(path)=file_picker(self.hwnd,"Eseguibile MCP\0*.exe\0\0"){
                    match external_mcp::cli(&path,artcraft){Ok(row)=>{self.register_external_mcp(std::iter::once(row).collect());},Err(e)=>self.toast(e)}
                }
            }
            Action::McpBlenderAuto => {
                if !self.mcp_edit_allowed(){return;}
                let Some(folder)=blender_folder_picker(self.hwnd) else{return;};
                let exe=match external_mcp::blender_in(&folder){Ok(exe)=>exe,Err(e)=>{self.toast(e);return;}};
                let prompt=format!("Set up the official Blender MCP server?\n{}\nClose all Blender windows before continuing. PeartoLauncher will download the server and its dependencies and install the extension in your Blender user preferences. Allow Online Access in Blender preferences for the local connection. Projects will be left alone.",exe.display());
                if unsafe{MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("Install Blender MCP").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                let root=self.root.clone();
                let Some(entry)=self.entries.iter().find(|e|e.id=="blender-mcp").cloned() else{return;};
                let (tx,rx)=std::sync::mpsc::channel();
                self.blender_setup=Some(rx);
                self.show_log("blender-mcp-install.log");
                std::thread::spawn(move||{let _=tx.send(installer::setup_blender(&root,&entry,&exe).map_err(|e|e.to_string()));});
                self.toast("Installing Blender MCP. See Logs for details.");
            }
            Action::McpBlenderUv => {
                if !self.mcp_edit_allowed(){return;}
                if let Some(path)=file_picker(self.hwnd,"Progetto Python\0pyproject.toml\0\0"){
                    match external_mcp::blender_uv(&path){Ok(row)=>{self.register_external_mcp(std::iter::once(row).collect());},Err(e)=>self.toast(e)}
                }
            }
            Action::McpDetectArtcraft => {
                if !self.mcp_edit_allowed(){return;}
                let mut rows=external_mcp::detect_artcraft();
                rows.retain(|name,_|!self.config.external_mcp.contains_key(name));
                if rows.is_empty(){self.toast("No new CLI found. Click Choose CLI to locate one.");}else{self.register_external_mcp(rows);}
            }
            Action::McpToggle(name) => {
                if !self.mcp_edit_allowed(){return;}
                let mut next=self.config.clone();
                let Some(spec)=next.external_mcp.get_mut(&name) else{return;};
                if !spec.enabled{
                    if let Err(e)=external_mcp::validate(&name,spec){self.toast(e);return;}
                    let detail=if spec.url.is_empty(){format!("{}\n{:?}",spec.command,spec.args)}else{spec.url.clone()};
                    let prompt=format!("Authorize {name} in connected apps?\n{detail}\nThe server can access data and change projects with your user permissions. Use only servers you trust. Close any agents running outside the launcher too.");
                    if unsafe{MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("Enable MCP").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                }
                spec.enabled=!spec.enabled;
                if self.save(next,false){self.toast("MCP updated.");}
            }
            Action::McpRemove(name) => {
                if !self.mcp_edit_allowed(){return;}
                if unsafe{MessageBoxW(self.hwnd,wide("Remove the MCP integration? Installed apps and command-line tools will be kept.").as_ptr(),wide("MCP Manager").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                let mut next=self.config.clone();next.external_mcp.remove(&name);
                if self.save(next,false){self.toast("Integration removed.");}
            }
            Action::McpCheck(name) => {
                if self.check.is_some(){self.toast("A check is already in progress.");return;}
                let payload=if let Some(key)=name.strip_prefix("ext-"){
                    let Some(spec)=self.config.external_mcp.get(key) else{return;};
                    external_mcp::validate(key,spec).map(|_|external_mcp::payload(spec))
                }else{mcp::builtin_payload(&self.root,&self.config,&name)};
                match payload{
                    Err(e)=>self.toast(e),
                    Ok(server)=>{
                        if server.get("command").is_some(){
                            let prompt=format!("Start this MCP server to check initialize and tools/list?\n{}\n{}",server["command"].as_str().unwrap_or(""),server["args"]);
                            if unsafe{MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("Check MCP").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                        }
                        self.check=Some(external_mcp::check(name,server));self.toast("Checking MCP…");
                    }
                }
            }
            Action::LinkAgent(kind) => {
                if !self.writable() || self.skill_busy() { return; }
                if kind == 5 && self.comfy_mcp_setup.as_ref().is_some_and(|task| task.enable) {
                    self.toast("Preparing the ComfyUI MCP integration.");
                    return;
                }
                if self.shared_configuration_in_use() { self.toast("Close any open agents before changing integrations."); return; }
                let mut next=self.config.clone();
                next.agent_links_configured = true;
                let enabled = match kind {
                    0 => { next.link_rea=!next.link_rea; next.link_rea },
                    1 => { next.link_wiki=!next.link_wiki; next.link_wiki },
                    2 => { next.link_remotion=!next.link_remotion; next.link_remotion },
                    4 => { next.link_n8n=!next.link_n8n; next.link_n8n },
                    5 => { next.link_comfy=!next.link_comfy; next.link_comfy },
                    6 => { next.link_browser_use=!next.link_browser_use; next.link_browser_use },
                    7 => { next.link_higgsfield=!next.link_higgsfield; next.link_higgsfield },
                    3 if next.link_local => { next.link_local=false; false },
                    _ => return,
                };
                let prepare_comfy = kind == 5 && enabled
                    && additional_mcp::present(&self.root, &self.config, additional_mcp::COMFY)
                    && !additional_mcp::comfy_installed(&self.root);
                if enabled && !prepare_comfy {
                    let ready=match kind {
                        0=>mcp::rea_status(&self.root,&self.config),
                        1=>mcp::wiki_status(&self.root,&self.config),
                        2=>remotion_mcp::status(&self.root,&self.config),
                        4=>additional_mcp::status(&self.root,&self.config,additional_mcp::N8N),
                        5=>additional_mcp::status(&self.root,&self.config,additional_mcp::COMFY),
                        6=>additional_mcp::status(&self.root,&self.config,additional_mcp::BROWSER),
                        7=>higgsfield::payload(&self.root).map(|_| ()),
                        _=>return,
                    };
                    if let Err(error)=ready { self.toast(error); return; }
                }
                let prompt=if kind == 7 && enabled { "Turn on Higgsfield for connected apps? Generations use your Higgsfield subscription credits." }
                    else if enabled { "Turn on the integration? MCP paths will be regenerated the next time you launch a managed agent. The current Atomic configuration will be backed up. Close any agents running outside the launcher too." }
                    else { "Turn off the managed integration? The next time the agent starts, it will remove only entries with PeartoLauncher IDs." };
                if unsafe {MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("Agent integrations").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)} != IDYES {return;}
                if prepare_comfy {
                    self.start_comfy_mcp_setup(true);
                    return;
                }
                if self.save(next,false) { self.toast("MCP integration updated."); }
            }
            Action::HiggsfieldConnect => {
                if !self.writable() || !self.config_valid { return; }
                if let Some((_, cancel)) = &self.higgsfield_login {
                    cancel.store(true, Ordering::Release);
                    return;
                }
                let root = self.root.clone();
                let cancel = Arc::new(AtomicBool::new(false));
                let pending = cancel.clone();
                let (tx, rx) = std::sync::mpsc::channel();
                std::thread::spawn(move || { let _ = tx.send(higgsfield::oauth::login(&root, &pending)); });
                self.higgsfield_login = Some((rx, cancel));
                self.toast("Finish signing in to Higgsfield in your browser.");
            }
            Action::HiggsfieldDisconnect => {
                if !self.writable() || self.higgsfield_login.is_some() { return; }
                let mut next = self.config.clone();
                next.link_higgsfield = false;
                if !self.save(next, false) { return; }
                match higgsfield::oauth::disconnect(&self.root) {
                    Ok(()) => self.toast("Higgsfield disconnected from PeartoLauncher."),
                    Err(error) => self.toast(error),
                }
            }
            Action::ToggleAtomicRouter => {
                if !self.writable() || self.skill_busy() { return; }
                if self.tabs.iter().any(|t| t.id=="atomic-agent") { self.toast("Close Atomic Agent before changing the router."); return; }
                let mut next=self.config.clone(); next.atomic_router=!next.atomic_router; next.agent_links_configured=true;
                if next.atomic_router && let Err(error)=atomic_router::prerequisites(&self.root,&self.config) { self.toast(error); return; }
                let prompt=if next.atomic_router { "Turn on the local router? Close all Atomic Agent windows, including any opened outside the launcher. The next managed launch starts llama.cpp and backs up the configuration. Custom endpoints will be kept." } else { "Turn off the local router? If Atomic uses the managed router, it will return to its default local endpoint the next time it starts." };
                if unsafe {MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("Atomic router").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)} != IDYES {return;}
                if self.save(next,false) { self.toast("Router preference saved. It takes effect the next time Atomic starts."); }
            }
            Action::DshHybrid(kind) => {
                if !self.writable() || self.skill_busy() || self.chatgpt_rx.is_some() { return; }
                if self.tabs.iter().any(|t|t.id=="deepseek-harness") {
                    self.toast("Close DeepSeek Harness before changing Hybrid mode."); return;
                }
                let mut next=self.config.clone();
                if kind==0 && next.dsh_hybrid {
                    next.dsh_hybrid=false;
                    if self.save(next,false) { self.toast("Hybrid mode turned off. Start a new DSH session."); }
                    return;
                }
                let Some(service)=&self.chatgpt else { self.toast("Connect ChatGPT in Account first."); return; };
                let cloud:Vec<String>=service.connection().models.iter().map(|m|m.slug.clone()).collect();
                if cloud.is_empty() { self.toast("No ChatGPT models are authorized. Reconnect your account."); return; }
                let local=match atomic_router::preset(&self.root,&self.config) { Ok((_,models))=>models, Err(e)=>{self.toast(e);return;} };
                if let Err(error)=atomic_router::engine(&self.root,&self.config) { self.toast(error); return; }
                if kind==0 {
                    if !cloud.contains(&next.dsh_hybrid_cloud) {
                        next.dsh_hybrid_cloud=cloud.iter().find(|m|m.eq_ignore_ascii_case("gpt-6")).unwrap_or(&cloud[0]).clone();
                    }
                    if !local.contains(&next.dsh_hybrid_worker) {
                        next.dsh_hybrid_worker=local.iter().find(|m|m.eq_ignore_ascii_case(&next.llm_default)&&m.to_ascii_lowercase().starts_with("qwen"))
                            .or_else(||local.iter().find(|m|m.to_ascii_lowercase().starts_with("qwen")&&!m.ends_with("-Vision")))
                            .unwrap_or(&local[0]).clone();
                    }
                    let prompt=format!("Turn on DSH Hybrid mode?\nCloud orchestrator: {}\nLocal worker: {}\n\nThe orchestrator may send prompts and tool results to OpenAI. The worker uses local GGUF. Start a new session after restarting.",next.dsh_hybrid_cloud,next.dsh_hybrid_worker);
                    if unsafe{MessageBoxW(self.hwnd,wide(&prompt).as_ptr(),wide("DSH Hybrid").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                    next.dsh_hybrid=true;
                } else if next.dsh_hybrid && kind==1 {
                    let Some(model) = self.choose_model(&cloud, &next.dsh_hybrid_cloud) else { return; };
                    next.dsh_hybrid_cloud = model;
                } else if next.dsh_hybrid && kind==2 {
                    let Some(model) = self.choose_model(&local, &next.dsh_hybrid_worker) else { return; };
                    next.dsh_hybrid_worker = model;
                } else {return;}
                if self.save(next,false) { self.toast("Hybrid settings saved. Open DSH and start a new session."); }
            },
            Action::AtomicFusion(kind) => {
                if !self.writable() || self.skill_busy() || self.chatgpt_rx.is_some() { return; }
                if self.tabs.iter().any(|t|t.id=="atomic-agent") {
                    self.toast("Close Atomic Agent before changing Fusion mode."); return;
                }
                let mut next=self.config.clone();
                if kind==0 && next.atomic_fusion {
                    next.atomic_fusion=false;
                    next.atomic_fusion_configured=true;
                    if self.save(next,false) { self.toast("Fusion turned off. Reopen Atomic Agent."); }
                    return;
                }
                if kind>=3 && kind<=5 && next.atomic_fusion {
                    let (values, current, suffix) = match kind {
                        3 => (peartolauncher::FUSION_WORKERS, next.fusion_workers(), ""),
                        4 => (peartolauncher::FUSION_MINUTES, next.fusion_minutes(), " min"),
                        5 => (peartolauncher::FUSION_OUTPUT, next.fusion_output(), ""),
                        _ => return,
                    };
                    let Some(value) = self.choose_option(values.iter()
                        .map(|&value| (format!("{value}{suffix}"), value == current)))
                        .and_then(|index| values.get(index).copied()) else { return; };
                    match kind {
                        3 => next.atomic_fusion_workers = value,
                        4 => next.atomic_fusion_minutes = value,
                        5 => next.atomic_fusion_output = value,
                        _ => return,
                    }
                    if self.save(next,false) { self.toast("Fusion limits saved. Reopen Atomic Agent."); }
                    return;
                }
                let Some(service)=&self.chatgpt else { self.toast("Connect ChatGPT in Account first."); return; };
                let cloud:Vec<String>=service.connection().models.iter().map(|m|m.slug.clone()).collect();
                if cloud.is_empty() { self.toast("No ChatGPT models are authorized. Reconnect your account."); return; }
                let local=match atomic_router::preset(&self.root,&self.config) { Ok((_,models))=>models, Err(e)=>{self.toast(e);return;} };
                if let Err(error)=atomic_router::engine(&self.root,&self.config) { self.toast(error); return; }
                if kind==0 {
                    if !cloud.contains(&next.atomic_fusion_cloud) {
                        next.atomic_fusion_cloud=cloud.iter().find(|m|m.eq_ignore_ascii_case("gpt-6")).unwrap_or(&cloud[0]).clone();
                    }
                    if !local.contains(&next.atomic_fusion_worker) {
                        next.atomic_fusion_worker=local.iter().find(|m|m.eq_ignore_ascii_case(&next.llm_default)&&m.to_ascii_lowercase().starts_with("qwen"))
                            .or_else(||local.iter().find(|m|m.to_ascii_lowercase().starts_with("qwen")&&!m.ends_with("-Vision")))
                            .unwrap_or(&local[0]).clone();
                    }
                    let prompt=format!("Turn on Atomic Fusion?\nCloud orchestrator: {}\nLocal worker: {}\n\nThe orchestrator may send prompts, relevant files, and tool results to OpenAI. The worker uses local GGUF. Atomic handles review and delegation. Close any external Atomic windows before reopening it.",next.atomic_fusion_cloud,next.atomic_fusion_worker);
                    if unsafe{MessageBoxW(self.hwnd,wide(&prompt).as_ptr(),wide("Atomic Fusion").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                    next.atomic_fusion=true;
                    next.atomic_fusion_configured=true;
                } else if next.atomic_fusion && kind==1 {
                    let Some(model) = self.choose_model(&cloud, &next.atomic_fusion_cloud) else { return; };
                    next.atomic_fusion_cloud = model;
                } else if next.atomic_fusion && kind==2 {
                    let Some(model) = self.choose_model(&local, &next.atomic_fusion_worker) else { return; };
                    next.atomic_fusion_worker = model;
                } else {return;}
                if self.save(next,false) { self.toast("Fusion settings saved. Reopen Atomic Agent."); }
            },
            Action::ChatGptSettings => { self.page(3); },
            Action::CloudAgent(agent, operation) => self.start_cloud_agent(agent, operation),
            Action::ChatGptDefault => {
                if !self.writable() || self.chatgpt_rx.is_some() { return; }
                if self.native_shared_app_open() { self.toast("Close DSH, Atomic, and LLM Wiki before changing the default model."); return; }
                let Some(service)=&self.chatgpt else { return; };
                let models=service.connection().models.clone();
                let current=self.config.chatgpt_default.clone();
                let choice=unsafe {
                    let menu=CreatePopupMenu();
                    if menu.is_null() { return; }
                    let flags=|selected:bool| MF_STRING | if selected { MF_CHECKED } else { MF_UNCHECKED };
                    AppendMenuW(menu,flags(current.is_empty()),1,wide("Automatic (local preferences)").as_ptr());
                    for (i,m) in models.iter().enumerate() {
                        let label=format!("{} · {}",m.name,m.slug).replace('&',"&&");
                        AppendMenuW(menu,flags(m.slug==current),i+2,wide(&label).as_ptr());
                    }
                    let mut point=POINT::default(); GetCursorPos(&mut point);
                    let choice=TrackPopupMenu(menu,TPM_RETURNCMD|TPM_NONOTIFY,point.x,point.y,0,self.hwnd,null()) as usize;
                    DestroyMenu(menu); choice
                };
                let selected=if choice==1 { String::new() } else if let Some(model)=choice.checked_sub(2).and_then(|i|models.get(i)) { model.slug.clone() } else { return; };
                let mut next=self.config.clone();
                next.chatgpt_default=selected.clone();
                if !selected.is_empty() {
                    if next.dsh_hybrid { next.dsh_hybrid_cloud=selected.clone(); }
                    if next.atomic_fusion { next.atomic_fusion_cloud=selected; }
                }
                if self.save(next,false) { self.toast("Default model saved."); }
            },
            Action::AccountUsage(url) => {
                if !open_shell(self.hwnd, url) { self.toast("Could not open the usage page."); }
            }
            Action::ChatGptLogin => {
                if self.chatgpt_rx.is_some(){if let Some(c)=&self.chatgpt_cancel{c.store(true,Ordering::Release);}self.toast("Cancelling sign-in…");return;}
                if !self.writable() || self.skill_busy(){return;}
                if self.native_shared_app_open(){self.toast("Close DSH, Atomic, and LLM Wiki before signing in.");return;}
                let prompt="Connect ChatGPT to use your plan in managed apps? Cloud models may send prompts, files, and tool results to OpenAI. GGUF models run locally. Limits and eligibility depend on your account.";
                if unsafe{MessageBoxW(self.hwnd,wide(prompt).as_ptr(),wide("ChatGPT account").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                let next=self.config.clone();
                if !self.save(next,false){return;}
                let previous=self.chatgpt.take();
                let cancel=Arc::new(AtomicBool::new(false));self.chatgpt_rx=Some(chatgpt::Service::login(self.root.clone(),cancel.clone(),previous));self.chatgpt_cancel=Some(cancel);self.toast("Finish authorizing in your browser.");
            },
            Action::ChatGptLogout => {
                if self.chatgpt.is_none() || !self.writable() || self.chatgpt_rx.is_some() || self.skill_busy(){return;}
                if self.native_shared_app_open(){self.toast("Close DSH, Atomic, and LLM Wiki before disconnecting.");return;}
                if unsafe{MessageBoxW(self.hwnd,wide("Disconnect ChatGPT from the launcher?").as_ptr(),wide("ChatGPT account").as_ptr(),MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION)}!=IDYES{return;}
                self.skill_rx=Some(chatgpt::Service::logout(self.root.clone(),self.chatgpt.take()));
                self.sync_live_bridges();
                self.toast("Disconnecting ChatGPT…");
            },
            Action::CheckUpdates => {
                if self.check.is_some() { self.toast("A check is already in progress."); return; }
                self.check=Some(updates::check()); self.toast("Checking official releases…");
            }
            Action::SaveProfile => {
                let Some(View::Edit(entry, external)) = &self.view else {
                    return;
                };
                let entry = *entry;
                let external = external.clone();
                let mode = self.field(6).trim().to_lowercase();
                let profile = Profile {
                    name: self.field(0).trim().into(),
                    program: self.field(1).trim().into(),
                    args: self.field(2),
                    cwd: self.field(3).trim().into(),
                    endpoint: self.field(4).trim().into(),
                    health: self.field(5).trim().into(),
                    terminal: matches!(
                        mode.as_str(),
                        "text" | "testo" | "conpty" | "sì" | "si" | "yes" | "1"
                    ),
                    conpty: mode == "conpty",
                    managed: entry.is_some_and(|i| {
                        self.config
                            .profiles
                            .get(&self.entries[i].id)
                            .is_some_and(|p| p.managed)
                    }),
                };
                if profile.name.is_empty()
                    || (profile.program.is_empty() && profile.endpoint.is_empty())
                {
                    self.toast("Enter a name and a program or web address.");
                    return;
                }
                if !profile.program.is_empty()
                    && !workspace::resolve(&self.root, &profile.program).is_file()
                {
                    self.toast("The selected program does not exist.");
                    return;
                }
                if !profile.endpoint.is_empty() && web_url(&profile.endpoint).is_none() {
                    self.toast("The web address must start with http:// or https://.");
                    return;
                }
                if profile.terminal && profile.program.is_empty() {
                    self.toast("Select a program to use the terminal.");
                    return;
                }
                let mut next = self.config.clone();
                let id = entry
                    .map(|i| self.entries[i].id.clone())
                    .or(external)
                    .unwrap_or_else(|| {
                        (1..)
                            .map(|n| format!("external-{n}"))
                            .find(|id| !next.profiles.contains_key(id))
                            .expect("an unused service identifier")
                    });
                next.profiles.insert(id.clone(), profile);
                if self.save(next, false) {
                    if let Some(i) = entry {
                        self.detail(i);
                    } else {
                        self.page(3);
                        self.start_tab(None, Some(id));
                    }
                    self.toast("Profile saved.");
                }
            }
            Action::BrowseProgram => {
                if let Some(path) = file_picker(self.hwnd, "Eseguibile Windows\0*.exe\0\0") {
                    let display = |p: &Path| {
                        p.strip_prefix(&self.root)
                            .unwrap_or(p)
                            .to_string_lossy()
                            .into_owned()
                    };
                    unsafe {
                        set_text(self.fields[1], &display(&path));
                        if let Some(parent) = path.parent() {
                            set_text(self.fields[3], &display(parent));
                        }
                    }
                }
            }
            Action::Backup => {
                if !self.writable() {
                    return;
                }
                let stamp = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis();
                let dest = self
                    .root
                    .join("Backups")
                    .join(format!("settings-{stamp}.json"));
                match storage::write_config(&dest, &self.config) {
                    Ok(()) => self.toast("Settings and profiles backed up."),
                    Err(e) => self.toast(format!("Backup failed: {e}")),
                }
            }
            Action::Restore => {
                if let Some(path) = file_picker(self.hwnd, "Backup JSON\0*.json\0\0") {
                    match storage::read_config(&path) {
                        Ok(config) => {
                            self.reset_fields();
                            self.view = Some(View::Restore(path, config));
                        }
                        Err(e) => self.toast(format!("Invalid backup: {e}")),
                    }
                }
            }
            Action::ApplyRestore => {
                if let Some(View::Restore(_, config)) = &self.view {
                    if self.save(config.clone(), true) {
                        self.page(3);
                        self.toast("Backup restored.");
                    }
                }
            }
            Action::Launch(i) => self.start_tab(Some(i), None),
            Action::LaunchComfy(i, mode, workflow) => self.start_tab_configured(Some(i), None, Some(mode), workflow),
            Action::LaunchWorkflow(i) => {
                if let Some((_,name)) = storage::WORKFLOWS.get(i) {
                    let path = self.root.join("Config/Workflows").join(name);
                    if let Err(error) = workflow::requirements(&path) { self.toast(error); return; }
                    if let Some(index) = self.entries.iter().position(|e| e.id == "comfyui-easy-install") {
                        if !self.runtime_ready(catalog_view::COMFY_RUNTIME) {
                            self.queue_workflow(i);
                            if self.runtime_pending(catalog_view::COMFY_RUNTIME) {
                                self.toast("ComfyUI is queued. Open the workflow after the installation finishes.");
                            }
                        } else {
                            self.start_tab_configured(Some(index), None, None, Some(i));
                        }
                    }
                }
            },
            Action::Stop(i) | Action::CloseTab(i) => self.stop(i),
            Action::Tab(i) => self.select_tab(i),
            Action::Prepare(i, j) => {
                if !self.writable() {
                    return;
                }
                if self.preparing.is_some() {
                    self.toast("Preparation is already in progress.");
                    return;
                }
                let e = &self.entries[i];
                let Some(path) = storage::destination(&self.root, e, &e.files[j]) else {
                    return;
                };
                let (root, id) = (self.root.clone(), e.id.clone());
                let (sender, receiver) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let result = storage::prepare(&root, &id, &path).map_err(|e| e.to_string());
                    let _ = sender.send((path, result));
                });
                self.preparing = Some((i, receiver));
                self.toast("Preparing the package…");
            }
            Action::ChooseVersion(i, p) => self.use_version(i, p),
            Action::Cancel(i) => {
                let job = &mut self.jobs[i];
                job.request.cancel.store(true, Ordering::Relaxed);
                if job.rx.is_none() {
                    job.finished = true;
                    job.failed = true;
                    job.phase = "Annullato".into();
                    self.pending.retain(|job| *job != i);
                } else {
                    job.phase = "Annullamento…".into();
                }
            }
            Action::Retry(i) => {
                if !self.writable() || !self.jobs[i].finished || !visible_download_jobs(&self.jobs).contains(&i) { return; }
                if self.jobs[i].skill.is_some() && (self.skill_rx.is_some() || self.shared_configuration_in_use()) {
                    self.toast("Close the agents before updating skills."); return;
                }
                let agent_runtime = self.jobs[i].install.and_then(|index| job_queue::agent_runtime(&self.entries[index].id));
                if let Some(index) = self.jobs[i].install {
                    if !self.ensure_install_requirements(index) { return; }
                }
                let waiting_for_llama = agent_runtime.is_some_and(|runtime| !self.runtime_ready(runtime));
                let path = &self.jobs[i].request.path;
                if (self.jobs[i].install.is_none() && path.is_file())
                    || self
                        .jobs
                        .iter()
                        .enumerate()
                        .any(|(n, other)| n != i && !other.finished && &other.request.path == path)
                {
                    self.toast("A transfer for this file is already in progress.");
                    return;
                }
                let job = &mut self.jobs[i];
                job.request.cancel = Arc::new(AtomicBool::new(false));
                job.finished = false;
                job.failed = false;
                job.phase = if waiting_for_llama { "Attesa llama.cpp".into() } else { "In coda".into() };
                job.received = 0;
                job.total = None;
                let install_log = job.install.map(|index| format!("{}-install.log", self.entries[index].id));
                self.pending.push_back(i);
                if let Some(name) = install_log { self.show_log(&name); }
            }
            Action::Import => {
                if !self.writable() {
                    return;
                }
                if let Some(path) = file_picker(self.hwnd, "Archivio ZIP\0*.zip\0\0") {
                    match storage::import_workflows(&self.root, &path) {
                        Ok(n) => self.toast(format!("Imported {n} workflows.")),
                        Err(e) => self.toast(format!("Import failed: {e}")),
                    }
                }
            }
            Action::Send => {
                let line = self.field(0);
                if let Some(i) = self.selected {
                    if let Some(process) = self.tabs[i].process.as_mut() {
                        if !process.input(format!("{line}\r")) {
                            self.toast("The process is not accepting input.");
                        } else {
                            unsafe {
                                set_text(self.fields[0], "");
                            }
                        }
                    } else {
                        self.toast("The terminal is inactive.");
                    }
                }
            }
            Action::ImportNexus => {
                if !self.writable() { return; }
                if let Some(db) = file_picker(self.hwnd, "Database legacy\0*.sqlite3;*.db\0\0") {
                    match legacy::preview(&db) {
                        Ok(preview) if preview.imported == 0 => {
                            self.toast(format!("No profiles to import. Skipped: {}. Excluded: {}.", preview.skipped, preview.excluded));
                        }
                        Ok(preview) => {
                            let (next, count) = legacy::merge(&self.config, &preview);
                            if count == 0 {
                                self.toast("All valid legacy profiles already exist. No duplicates were created.");
                                return;
                            }
                            let prompt = format!(
                                "Import {count} new profiles from the legacy database?\n\n{} already present, {} skipped, {} excluded (RAG Studio and NexusBrain Chat).\n\nThis preserves the source and imports profiles only. Check the paths before opening the apps.",
                                preview.imported - count, preview.skipped, preview.excluded
                            );
                            let confirm = unsafe { MessageBoxW(
                                self.hwnd, wide(&prompt).as_ptr(), wide("Import legacy profiles").as_ptr(),
                                MB_YESNO | MB_ICONQUESTION,
                            ) };
                            if confirm == IDYES {
                                if self.save(next, false) {
                                    self.toast(format!("Imported {count} external profiles. Check the programs and paths."));
                                    self.log(format!("Legacy profile import: {count} profiles imported, {} skipped, {} excluded", preview.skipped, preview.excluded));
                                }
                            }
                        }
                        Err(error) => self.toast(format!("Could not import legacy profiles: {error}")),
                    }
                }
            }
            Action::ListScroll(delta) => {
                let max = match self.view {
                    Some(View::Detail(i)) => self.entries[i].files.len(),
                    _ if self.page == 1 => self.activity_max.saturating_add(1),
                    _ if self.page == 2 => self.log_output_max.saturating_add(1),
                    _ => 0,
                };
                self.list_offset = self
                    .list_offset
                    .saturating_add_signed(delta as isize)
                    .min(max.saturating_sub(1));
            }
        }
    }
}

fn find_executable(dir: &Path, test: impl Fn(&str) -> bool) -> Option<PathBuf> {
    let mut remaining = vec![(dir.to_owned(), 0)];
    let mut inspected = 0;
    while let Some((dir, depth)) = remaining.pop() {
        for item in fs::read_dir(dir).into_iter().flatten().flatten() {
            inspected += 1;
            if inspected > 10_000 {
                return None;
            }
            let Ok(kind) = item.file_type() else { continue };
            if kind.is_file() && test(&item.file_name().to_string_lossy().to_lowercase()) {
                return Some(item.path());
            }
            if kind.is_dir() && depth < 4 {
                remaining.push((item.path(), depth + 1));
            }
        }
    }
    None
}

fn update(hwnd: HWND, children: bool) {
    unsafe {
        if children {
            let mut r = RECT::default();
            GetClientRect(hwnd, &mut r);
            use_app(|app| app.children(r.right, r.bottom));
        }
        InvalidateRect(hwnd, null(), 0);
    }
}

// Preserve the exact placement, including the maximized state, when toggling
// borderless fullscreen on the monitor hosting the launcher.
struct FullscreenState {
    style: i32,
    placement: WINDOWPLACEMENT,
}
thread_local! {
    static FULLSCREEN: RefCell<Option<FullscreenState>> = const { RefCell::new(None) };
}
fn toggle_fullscreen(hwnd: HWND) {
    // Release the RefCell borrow before Win32 sends synchronous WM_SIZE messages.
    let previous = FULLSCREEN.with(|state| state.borrow_mut().take());
    unsafe {
        if let Some(state) = previous {
            let style = state.style & !((WS_MAXIMIZE | WS_MINIMIZE) as i32);
            SetWindowLongW(hwnd, GWL_STYLE, style);
            SetWindowPlacement(hwnd, &state.placement);
            SetWindowPos(hwnd, null_mut(), 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
        } else {
            let mut placement = WINDOWPLACEMENT::default();
            placement.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            if GetWindowPlacement(hwnd, &mut placement) == 0 { return; }
            let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO::default();
            info.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
            if GetMonitorInfoW(monitor, &mut info) == 0 { return; }
            let style = GetWindowLongW(hwnd, GWL_STYLE);
            FULLSCREEN.with(|state| *state.borrow_mut() = Some(FullscreenState { style, placement }));
            if IsZoomed(hwnd) != 0 { ShowWindow(hwnd, SW_RESTORE); }
            SetWindowLongW(hwnd, GWL_STYLE,
                style & !((WS_OVERLAPPEDWINDOW | WS_MAXIMIZE | WS_MINIMIZE) as i32));
            let r = info.rcMonitor;
            SetWindowPos(hwnd, null_mut(), r.left, r.top, r.right-r.left, r.bottom-r.top,
                SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_FRAMECHANGED);
        }
    }
    update(hwnd, true);
}

fn key(hwnd: HWND, code: u16, target: HWND) -> bool {
    let ctrl = (unsafe { GetKeyState(VK_CONTROL as i32) }) < 0;
    let shift = (unsafe { GetKeyState(VK_SHIFT as i32) }) < 0;
    use_app(|app| {
        let action = if target == hwnd && ctrl && code == b'C' as u16 && app.copy_log_selection() {
            return true;
        } else if target == hwnd && code == VK_ESCAPE && app.log_open() && app.log_selection.as_ref().is_some_and(|s| !s.dragging) {
            app.log_selection = None;
            return true;
        } else if ctrl && code == DOWNLOAD_SHORTCUT {
            Some(Action::Page(1))
        } else if ctrl && code == LOG_SHORTCUT {
            Some(Action::Page(2))
        } else if ctrl && code == b'F' as u16 {
            app.page(0);
            Some(Action::Search)
        } else if ctrl
            && code == b'C' as u16
            && target == hwnd
            && app.selected.is_some_and(|i| app.tabs[i].terminal)
        {
            if let Some(process) = app.selected.and_then(|i| app.tabs[i].process.as_mut()) {
                process.input("\u{3}".into());
            }
            return true;
        } else if code == VK_ESCAPE && !app.view.is_none() {
            Some(Action::Home)
        } else if code == VK_RETURN
            && app.selected.is_some_and(|i| app.tabs[i].terminal)
            && app.fields.first() == Some(&target)
        {
            Some(Action::Send)
        } else if code == VK_TAB {
            let mut controls: Vec<_> = app.fields.iter().copied().filter(|&field| unsafe { IsWindowVisible(field) != 0 }).collect();
            if app.page == 0 && app.view.is_none() && app.selected.is_none() {
                controls.push(app.search);
            }
            let count = app.hits.len() + controls.len();
            if count > 0 {
                let pos = if target == hwnd {
                    app.focus
                } else {
                    controls
                        .iter()
                        .position(|&edit| edit == target)
                        .map(|i| app.hits.len() + i)
                };
                let next = pos
                    .map(|i| {
                        if shift {
                            (i + count - 1) % count
                        } else {
                            (i + 1) % count
                        }
                    })
                    .unwrap_or(if shift { count - 1 } else { 0 });
                if next < app.hits.len() {
                    app.focus = Some(next);
                    unsafe {
                        SetFocus(hwnd);
                    }
                } else {
                    app.focus = None;
                    unsafe {
                        SetFocus(controls[next - app.hits.len()]);
                    }
                }
            }
            return true;
        } else if target == hwnd && app.page == 1 && app.view.is_none() && app.selected.is_none()
            && matches!(code, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END) {
            Some(Action::ListScroll(match code {
                VK_UP => -69, VK_DOWN => 69,
                VK_PRIOR => -(app.activity_visible as i32), VK_NEXT => app.activity_visible as i32,
                VK_HOME => -(app.activity_max as i32), _ => app.activity_max as i32,
            }))
        } else if target == hwnd && app.page == 2 && app.view.is_none() && app.selected.is_none()
            && matches!(code, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END) {
            Some(Action::ListScroll(match code {
                VK_UP => 1, VK_DOWN => -1,
                VK_PRIOR => app.log_visible as i32, VK_NEXT => -(app.log_visible as i32),
                VK_HOME => app.log_output_max as i32, _ => -(app.log_output_max as i32),
            }))
        } else if target == hwnd && app.settings_open()
            && matches!(code, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END) {
            Some(Action::SettingsScroll(match code {
                VK_UP => -60, VK_DOWN => 60,
                VK_PRIOR => -app.settings_height, VK_NEXT => app.settings_height,
                VK_HOME => -app.settings_max, _ => app.settings_max,
            }))
        } else if target == hwnd && app.catalog_drawer_open()
            && matches!(code, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END) {
            Some(Action::DetailScroll(match code {
                VK_UP => -60, VK_DOWN => 60,
                VK_PRIOR => -app.detail_height, VK_NEXT => app.detail_height,
                VK_HOME => -app.detail_max, _ => app.detail_max,
            }))
        } else if target == hwnd && app.selected.is_none() && app.view.is_none() && app.page == 0
            && matches!(code, VK_UP | VK_DOWN | VK_PRIOR | VK_NEXT | VK_HOME | VK_END) {
            Some(Action::CatalogScroll(match code {
                VK_UP => -80, VK_DOWN => 80,
                VK_PRIOR => -app.catalog_height, VK_NEXT => app.catalog_height,
                VK_HOME => -app.catalog_max, _ => app.catalog_max,
            }))
        } else if target == hwnd && matches!(code, VK_RETURN | VK_SPACE) {
            app.focus
                .and_then(|i| app.hits.get(i))
                .map(|hit| hit.action.clone())
        } else {
            None
        };
        if let Some(action) = action {
            app.act(action);
            true
        } else {
            false
        }
    })
    .unwrap_or(false)
}

unsafe extern "system" fn procedure(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SETFOCUS => {
                // The top-level window can regain focus after the controller's
                // initial hand-off. Defer the transfer until Win32 settles.
                PostMessageW(hwnd, WEBVIEW_TERMINAL_FOCUS, 0, 0);
            }
            WEBVIEW_TERMINAL_FOCUS => {
                use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetFocus;
                if GetFocus() == hwnd && GetForegroundWindow() == hwnd {
                    let browser = use_app(|app| {
                        let tab = app.tabs.get(app.selected?)?;
                        tab.embedded_terminal.then(|| tab.browser.clone()).flatten()
                    }).flatten();
                    if let Some(browser) = browser {
                        workspace::focus_visible_browser(&browser);
                    }
                }
                return 0;
            }
            WEBVIEW_PERMISSION => {
                workspace::process_permissions(hwnd);
                return 0;
            }
            WEBVIEW_SHORTCUT => {
                if w == FULLSCREEN_SHORTCUT {
                    toggle_fullscreen(hwnd);
                } else if matches!(w, 1 | 2) {
                    use_app(|app| app.page(w));
                    update(hwnd, true);
                }
                return 0;
            }
            WM_ERASEBKGND => return 1,
            WM_PAINT => {
                let mut paint = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut paint);
                let mut r = RECT::default();
                GetClientRect(hwnd, &mut r);
                use_app(|app| {
                    if let Some(surface) = Surface::new(dc, r.right, r.bottom) {
                        app.render(&Canvas::new(surface.dc), r.right, r.bottom);
                        BitBlt(dc, 0, 0, r.right, r.bottom, surface.dc, 0, 0, SRCCOPY);
                    }
                });
                EndPaint(hwnd, &paint);
                return 0;
            }
            WM_TIMER => {
                let (changed, close) = use_app(|app| {
                    let changed = app.tick();
                    let close = app.close_after_operation && app.chatgpt_rx.is_none()
                        && !app.operation_blocks_exit();
                    (changed, close)
                }).unwrap_or_default();
                if close {
                    DestroyWindow(hwnd);
                } else if changed {
                    update(hwnd, true);
                }
                return 0;
            }
            WM_SIZE => {
                update(hwnd, true);
                return 0;
            }
            WM_GETMINMAXINFO => {
                let min = &mut *(l as *mut MINMAXINFO);
                min.ptMinTrackSize.x = 640;
                min.ptMinTrackSize.y = 660;
                return 0;
            }
            WM_MOUSEMOVE => {
                let (x, y) = ((l as u16 as i16) as i32, ((l >> 16) as u16 as i16) as i32);
                use_app(|app| {
                    app.hover = (x, y);
                    app.drag_log_selection(x,y);
                    if let Some((pane, grab)) = app.list_drag {
                        if let Some(bar) = app.list_bars.iter().find(|b| b.pane == pane).copied() {
                            app.set_list_position(bar, y, grab);
                        }
                    }
                    if let (Some(grab), Some((track, thumb))) = (app.catalog_drag, app.catalog_bar) {
                        let travel = (track.bottom - track.top - (thumb.bottom - thumb.top)).max(1);
                        let pos = (y - track.top - grab).clamp(0, travel);
                        if app.catalog_drawer_open() {
                            app.detail_scroll = ((pos as i64 * app.detail_max as i64) / travel as i64) as i32;
                        } else if app.settings_open() {
                            app.settings_scroll = ((pos as i64 * app.settings_max as i64) / travel as i64) as i32;
                        } else {
                            app.offset = ((pos as i64 * app.catalog_max as i64) / travel as i64) as i32;
                        }
                        app.focus = None;
                    }
                });
                let dragging_settings = use_app(|app| app.settings_open() && app.catalog_drag.is_some()).unwrap_or(false);
                update(hwnd, dragging_settings);
                return 0;
            }
            WM_LBUTTONDOWN => {
                let (x, y) = ((l as u16 as i16) as i32, ((l >> 16) as u16 as i16) as i32);
                use_app(|app| {
                    if let Some(bar) = app.list_bars.iter().find(|b| contains(b.track, x, y)).copied() {
                        let grab = if contains(bar.thumb, x, y) { y - bar.thumb.top } else {
                            let grab = (bar.thumb.bottom - bar.thumb.top) / 2;
                            app.set_list_position(bar, y, grab);
                            grab
                        };
                        app.list_drag = Some((bar.pane, grab));
                        app.focus = None;
                        SetCapture(hwnd);
                        return;
                    }
                    if let Some((_, thumb)) = app.catalog_bar {
                        if contains(thumb, x, y) {
                            app.catalog_drag = Some(y - thumb.top);
                            app.focus = None;
                            SetCapture(hwnd);
                            return;
                        }
                    }
                    if app.catalog_drawer_open() {
                        let mut client = RECT::default();
                        GetClientRect(hwnd, &mut client);
                        let bounds = app.detail_bounds.unwrap_or_else(|| ui::visible_modal_bounds(app.sidebar_width(client.right)+30,client.right-30,client.bottom,app.has_top_bar()));
                        if !contains(bounds,x,y) {
                            app.page(0);
                            return;
                        }
                    }
                    if app.begin_log_selection(x,y) {
                        SetCapture(hwnd);
                        return;
                    }
                    app.log_selection = None;
                    let selected = app.hits.iter().position(|hit| contains(hit.bounds, x, y));
                    if let Some(i) = selected {
                        app.focus = Some(i);
                        app.act(app.hits[i].action.clone());
                    }
                });
                if use_app(|app| app.log_selection.as_ref().is_some_and(|s| s.dragging)).unwrap_or(false) { SetFocus(hwnd); }
                update(hwnd, true);
                return 0;
            }
            WM_LBUTTONUP => {
                let dragged = use_app(|app| {
                    let list = app.list_drag.take().is_some();
                    let catalog = app.catalog_drag.take().is_some();
                    let (x,y)=((l as u16 as i16) as i32,((l >> 16) as u16 as i16) as i32);
                    app.drag_log_selection(x,y);
                    let log = app.end_log_selection();
                    list || catalog || log
                }).unwrap_or(false);
                if dragged || GetCapture() == hwnd { ReleaseCapture(); update(hwnd, false); return 0; }
            }
            WM_RBUTTONUP => {
                let (x,y)=((l as u16 as i16) as i32,((l >> 16) as u16 as i16) as i32);
                let copied=use_app(|app| {
                    if app.log_frame.as_ref().is_some_and(|f| f.contains(x,y)) {app.copy_log_selection()} else {false}
                }).unwrap_or(false);
                if copied {update(hwnd,false);return 0;}
            }
            WM_CAPTURECHANGED => {
                use_app(|app| {
                    app.catalog_drag = None; app.list_drag = None; app.end_log_selection();
                });
            }
            WM_MOUSEWHEEL => {
                let delta = ((w >> 16) as u16 as i16) as i32;
                use_app(|app| {
                    if app.selected.is_none() {
                        if app.view.is_none() && app.page == 0 && (w & 0x0008)!=0 {
                            app.catalog_wheel=app.catalog_wheel.saturating_add(delta);
                            let steps=app.catalog_wheel/120;
                            app.catalog_wheel%=120;
                            if steps!=0 { app.act(Action::CatalogZoom(steps)); }
                            return;
                        }
                        app.catalog_wheel=0;
                        let action = if app.catalog_drawer_open() {
                            Action::DetailScroll(-delta)
                        } else if app.view.is_none() && app.page == 0 {
                            Action::CatalogScroll(-delta)
                        } else if app.settings_open() {
                            Action::SettingsScroll(-delta)
                        } else if app.page == 2 && app.view.is_none() {
                            let mut point = POINT { x: (l as u16 as i16) as i32, y: ((l >> 16) as u16 as i16) as i32 };
                            ScreenToClient(hwnd, &mut point);
                            let mut bounds = RECT::default();
                            GetClientRect(hwnd, &mut bounds);
                            let left = app.sidebar_width(bounds.right) + 30;
                            let source_right = left + log_view::source_width(bounds.right - 30 - left);
                            if point.x >= left && point.x < source_right {
                                Action::LogSources(if delta < 0 { 3 } else { -3 })
                            } else {
                                Action::ListScroll(if delta > 0 { 3 } else { -3 })
                            }
                        } else if app.page == 1 && app.view.is_none() {
                            Action::ListScroll(-delta)
                        } else {
                            Action::ListScroll(if delta < 0 { 2 } else { -2 })
                        };
                        app.act(action);
                    }
                });
                update(hwnd, true);
                return 0;
            }
            WM_COMMAND => {
                if w as u16 == SEARCH && (w >> 16) as u16 == EN_CHANGE as u16 {
                    use_app(|app| {
                        app.query = get_text(app.search);
                        app.filter = catalog_view::filter_for_query(app.filter, &app.query);
                        app.offset = 0;
                        app.focus = None;
                    });
                    update(hwnd, false);
                }
                return 0;
            }
            WM_CTLCOLOREDIT => {
                let dc = w as HDC;
                SetTextColor(dc, color(WHITE));
                SetBkColor(dc, color(PANEL));
                return use_app(|app| app.field_brush as isize)
                    .unwrap_or_else(|| GetStockObject(DC_BRUSH) as isize);
            }
            WM_CLOSE => {
                match use_app(App::close_request) {
                    Some(CloseRequest::Ready) => {},
                    Some(CloseRequest::AlreadyScheduled) => return 0,
                    Some(CloseRequest::CanceledLogin) => {
                        update(hwnd, true);
                        return 0;
                    }
                    Some(CloseRequest::ConfirmInterrupt) => {
                        let prompt = "Some operations are active or queued. Exiting PeartoLauncher will interrupt them. Exit now?";
                        if MessageBoxW(hwnd, wide(prompt).as_ptr(), wide(TITLE).as_ptr(),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) != IDYES
                        {
                            return 0;
                        }
                        if use_app(|app| {
                            let wait = app.operation_blocks_exit();
                            if wait {
                                app.close_after_operation = true;
                                app.toast("PeartoLauncher will close when the operation finishes.");
                            }
                            wait
                        }).unwrap_or(true) {
                            update(hwnd, true);
                            return 0;
                        }
                    }
                    Some(CloseRequest::ConfirmAfterOperation) => {
                        let prompt = "A setup or installation must finish before exiting. Close PeartoLauncher when it finishes? This will interrupt any other active downloads or installations.";
                        let yes = MessageBoxW(hwnd, wide(prompt).as_ptr(), wide(TITLE).as_ptr(),
                            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2) == IDYES;
                        use_app(|app| {
                            app.close_after_operation = yes;
                            if yes { app.toast("PeartoLauncher will close when the operation finishes."); }
                        });
                        update(hwnd, true);
                        return 0;
                    }
                    None => return 0,
                }
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, w, l)
    }
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    if let Some(mode) = args.next() {
        if mode == "--clm-service" { std::process::exit(clm_runtime::entry()); }
        if mode == "--remotion-mcp" {
            let success = args.next().is_some_and(|path| remotion_mcp::run(Path::new(&path)).is_ok());
            std::process::exit(if success { 0 } else { 1 });
        }
        if mode == "--additional-mcp" {
            let success = args.next().and_then(|id| id.into_string().ok()).zip(args.next())
                .is_some_and(|(id, path)| additional_mcp::run(Path::new(&path), &id).is_ok());
            std::process::exit(if success { 0 } else { 1 });
        }
        if mode == "--higgsfield-mcp" {
            let success = args.next().is_some_and(|path| higgsfield::run(Path::new(&path)).is_ok());
            std::process::exit(if success { 0 } else { 1 });
        }
        if mode == "--shared-mcp-stdio" {
            let success = args.next().zip(args.next().and_then(|name| name.into_string().ok()))
                .is_some_and(|(root, name)| cloud_agents::run_stdio(Path::new(&root), &name).is_ok());
            std::process::exit(if success { 0 } else { 1 });
        }
    }
    std::process::exit(run());
}

fn run() -> i32 {
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_SYSTEM_AWARE);
        let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let module = GetModuleHandleW(null());
        let name = wide("NativePeartoLauncher");
        let mut class = WNDCLASSW::default();
        class.lpszClassName = name.as_ptr();
        class.hInstance = module;
        class.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        class.hIcon = LoadIconW(module, std::ptr::without_provenance(1));
        class.lpfnWndProc = Some(procedure);
        if RegisterClassW(&class) == 0 {
            return 1;
        }
        let ex = 0;
        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let mut bounds = rect(0, 0, 1280, 800);
        AdjustWindowRectEx(&mut bounds, style, 0, ex);
        let hwnd = CreateWindowExW(
            ex,
            name.as_ptr(),
            wide(TITLE).as_ptr(),
            style,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            bounds.right - bounds.left,
            bounds.bottom - bounds.top,
            null_mut(),
            null_mut(),
            module,
            null(),
        );
        if hwnd.is_null() {
            return 1;
        }
        APP.with(|slot| {
            *slot.borrow_mut() = Some(App::new(hwnd));
        });
        ShowWindow(hwnd, SW_SHOW);
        update(hwnd, true);
        UpdateWindow(hwnd);
        SetTimer(hwnd, 1, 180, None);
        let mut message = MSG::default();
        loop {
            let code = GetMessageW(&mut message, null_mut(), 0, 0);
            if code <= 0 {
                break;
            }
            let launcher_key = message.message == WM_KEYDOWN;
            if launcher_key && message.wParam as u16 == VK_F11 {
                // Bit 30 distinguishes the first keydown from keyboard autorepeat.
                if message.lParam & (1isize << 30) == 0 { toggle_fullscreen(hwnd); }
                continue;
            }
            if launcher_key && key(hwnd, message.wParam as u16, message.hwnd) {
                update(hwnd, true);
                continue;
            }
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        KillTimer(hwnd, 1);
        APP.with(|slot| {
            if let Some(mut app) = slot.borrow_mut().take() {
                for tab in app.tabs.drain(..) {
                    if let Some(browser) = &tab.browser {
                        workspace::close_browser(browser);
                    }
                }
                for job in &app.jobs {
                    job.request.cancel.store(true, Ordering::Relaxed);
                }
                if let Some(task) = &app.comfy_mcp_setup { task.cancel.store(true, Ordering::Relaxed); }
                DeleteObject(app.field_font);
                DeleteObject(app.field_brush);
            }
        });
        DestroyWindow(hwnd);
        CoUninitialize();
        message.wParam as i32
    }
}
