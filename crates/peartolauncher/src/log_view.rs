// Presentation only: never change the log on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level { Info, Warning, Error }

pub fn level(line: &str) -> Level {
    let s = line.to_lowercase();
    if ["##err|", "##fatal|", "error:", "[error]", "[fatal]", "traceback (", "errore", "non riuscit", "exception:", "panic:", "failed:"]
        .iter().any(|needle| s.contains(*needle)) { Level::Error }
    else if ["##warn|", "warning", "[warn]", "avviso", "attenzione:"].iter().any(|needle| s.contains(*needle)) { Level::Warning }
    else { Level::Info }
}

pub fn process_log_matches(name: &str, id: &str, owns_router: bool) -> bool {
    name != "launcher.log" && (name == format!("{id}.log") || (owns_router && name == "atomic-router.log"))
}
pub fn logs_on_tab_close(id: &str, router_related: bool, router_in_use: bool) -> Vec<String> {
    let mut names = vec![format!("{id}.log")];
    if router_related && !router_in_use {
        names.push("atomic-router.log".into());
    }
    names
}

pub fn install_log_matches(name: &str, id: &str) -> bool {
    name == format!("{id}-install.log")
}

pub fn is_install_log(name: &str) -> bool {
    name.ends_with("-install.log") || archived_install_id(name).is_some()
}

pub fn archived_install_id(name: &str) -> Option<&str> {
    name.strip_suffix(".log")
        .and_then(|stem| stem.rsplit_once("-install-"))
        .filter(|(_, stamp)| !stamp.is_empty() && stamp.bytes().all(|b| b.is_ascii_digit()))
        .map(|(id, _)| id)
}

pub fn installation_succeeded(tail: &str) -> bool {
    // Retain recognition of installation logs written by earlier versions.
    let resource = |line: &str| {
        line.starts_with("[Launcher] Resource:") || line.starts_with("[Launcher] Risorsa:")
    };
    let transferred = |line: &str| matches!(line,
        "[Launcher] Transfer complete" | "[Launcher] File already cached"
        | "[Launcher] Trasferimento completato" | "[Launcher] File già disponibile nella cache"
    );
    // Dependency downloads can have a separate log without an installer result.
    let lines: Vec<_> = tail.lines().map(str::trim).filter(|line| !line.is_empty()).collect();
    if lines.first().is_some_and(|line| resource(line))
        && lines.last().is_some_and(|line| transferred(line))
        && lines.iter().all(|line| resource(line) || transferred(line))
    {
        return true;
    }
    const ATTEMPT_START_OR_ERROR: &[&str] = &[
        "[Launcher] ERROR:", "[Launcher] Error:", "Error:", "[Launcher] Installing:",
        "Official source:", "[Launcher] Automatic Blender MCP setup",
        "[Launcher] ERRORE:", "[Launcher] Errore:", "Errore:", "[Launcher] Installazione:",
        "Fonte ufficiale:", "[Launcher] Configurazione automatica Blender MCP",
    ];
    for line in lines.into_iter().rev() {
        if matches!(line,
            "[Launcher] Installed" | "[Launcher] Installation complete" | "Skill update complete"
            | "[Launcher] Installato" | "[Launcher] Installazione completata" | "Aggiornamento skill completato"
        ) {
            return true;
        }
        if matches!(line,
            "[Launcher] Version prepared. Failed to register the profile."
            | "[Launcher] Versione preparata. Registrazione del profilo non riuscita."
        ) || ATTEMPT_START_OR_ERROR.iter().any(|prefix| line.starts_with(prefix)) {
            return false;
        }
    }
    false
}

#[cfg(test)]
#[test]
fn hides_successful_install_logs_and_keeps_failed_or_unfinished_attempts() {
    assert!(is_install_log("pinokio-install.log"));
    assert!(is_install_log("pinokio-install-123.log"));
    assert_eq!(archived_install_id("pinokio-install-123.log"), Some("pinokio"));
    assert!(!is_install_log("pinokio.log"));

    let success = "[Launcher] Installed\r\n";
    assert!(installation_succeeded(success));
    assert!(installation_succeeded("[Launcher] ERROR: download\nSkill update complete"));
    assert!(!installation_succeeded(&format!("{success}[Launcher] ERROR: registration")));
    assert!(!installation_succeeded(&format!("{success}[Launcher] Installing: Pinokio")));
    let transfer = "[Launcher] Resource: model.gguf\n[Launcher] Transfer complete";
    assert!(installation_succeeded(transfer));
    assert!(!installation_succeeded(&format!("{transfer}\n[Launcher] Resource: next.gguf")));

    assert!(installation_succeeded("[Launcher] Installato"));
    assert!(installation_succeeded("[Launcher] Risorsa: model.gguf\n[Launcher] Trasferimento completato"));
    assert!(!installation_succeeded(&format!("{success}[Launcher] ERRORE: registrazione")));
}


pub fn source_width(width: i32) -> i32 { (width / 4).clamp(180, 270) }

pub fn clipboard_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\n' => out.push(ch),
            '\t' => out.push_str("    "),
            _ if !ch.is_control() => out.push(ch),
            _ => {}
        }
    }
    out
}

#[derive(Debug)]
pub struct Row<'a> { pub severity: Level, pub text: &'a str, pub start: usize }
pub fn layout(text: &str, columns: usize) -> Vec<Row<'_>> {
    let mut result = Vec::new();
    let columns = columns.max(1);
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let content = line.strip_suffix('\n').unwrap_or(line);
        let severity = level(content);
        let mut start = 0;
        for (i, (byte, _)) in content.char_indices().enumerate() {
            if i > 0 && i % columns == 0 {
                result.push(Row { severity, text: &content[start..byte], start: offset+start });
                start = byte;
            }
        }
        result.push(Row { severity, text: &content[start..], start: offset+start });
        offset += line.len();
    }
    result
}
#[cfg(test)]
pub fn rows(text: &str, columns: usize) -> Vec<(Level, String)> {
    layout(&normalize(text), columns).iter().map(|r| (r.severity,r.text.into())).collect()
}

#[derive(Debug)]
pub struct Selection {
    pub source: String, pub text: String, pub anchor: usize, pub end: usize, pub dragging: bool,
}
impl Selection {
    pub fn bounds(&self) -> std::ops::Range<usize> { self.anchor.min(self.end)..self.anchor.max(self.end) }
    pub fn selected(&self) -> &str { self.text.get(self.bounds()).unwrap_or("") }
}

// Each displayed row has its own GDI-measured character edges. Byte offsets
// remain valid for Unicode and when a window resize changes soft wrapping.
pub struct HitRow { pub edges: Vec<(usize, i32)> }
pub struct Frame {
    pub source: String, pub text: String,
    pub left: i32, pub right: i32, pub top: i32, pub bottom: i32, pub text_y: i32,
    pub text_x: i32, pub rows: Vec<HitRow>,
}
impl Frame {
    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn shift(&mut self, dy: i32) { self.top += dy; self.bottom += dy; self.text_y += dy; }
    pub fn point(&self, x: i32, y: i32) -> Option<usize> {
        if self.rows.is_empty() { return None; }
        let i = ((y-self.text_y).div_euclid(19)).max(0) as usize;
        if i >= self.rows.len() { return self.rows.last()?.edges.last().map(|e|e.0); }
        let edges = &self.rows[i].edges;
        let relative = x-self.text_x;
        for pair in edges.windows(2) {
            if relative < pair[0].1 + (pair[1].1-pair[0].1)/2 { return Some(pair[0].0); }
        }
        edges.last().map(|e|e.0)
    }
}

pub fn range(total: usize, visible: usize, offset: usize) -> std::ops::Range<usize> {
    let end = total.saturating_sub(offset.min(total.saturating_sub(visible)));
    end.saturating_sub(visible)..end
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn clipboard_preserves_unicode_and_existing_windows_newlines() {
        assert_eq!(clipboard_text("è\r\nsecond\nlast\tline"), "è\r\nsecond\r\nlast\tline");
    }
    #[test] fn wraps_and_preserves_all_severities_in_order() {
        assert_eq!(rows("start\nWARNING: abc\n##ERR|bad\nend", 40).iter().map(|r| r.0).collect::<Vec<_>>(), vec![Level::Info,Level::Warning,Level::Error,Level::Info]);
        assert_eq!(rows("èéà", 2).len(), 2);
    }
    #[test] fn closing_uses_exact_log_ownership() {
        assert!(process_log_matches("atomic-agent.log", "atomic-agent", false));
        assert!(process_log_matches("atomic-router.log", "atomic-agent", true));
        assert!(!process_log_matches("atomic-router.log", "atomic-agent", false));
        assert!(!process_log_matches("atomic-agent-install.log", "atomic-agent", true));
        assert!(!process_log_matches("launcher.log", "launcher", false));
        assert!(install_log_matches("atomic-agent-install.log", "atomic-agent"));
        assert!(!install_log_matches("atomic-agent-install-123.log", "atomic-agent"));
    }
    #[test] fn tab_close_hides_only_owned_process_logs() {
        assert_eq!(logs_on_tab_close("deepseek-harness", true, true), vec!["deepseek-harness.log".to_owned()]);
        assert_eq!(logs_on_tab_close("atomic-agent", true, false), vec!["atomic-agent.log".to_owned(), "atomic-router.log".to_owned()]);
        assert_eq!(logs_on_tab_close("comfyui-portable", false, false), vec!["comfyui-portable.log".to_owned()]);
    }
    #[test] fn selection_preserves_unicode_and_real_newlines_without_soft_breaks() {
        let text = normalize("abècd\r\nsecond\tline");
        let r = layout(&text, 3);
        assert_eq!(r[1].start, "abè".len());
        let selection = Selection { source:"a".into(), text:text.clone(), anchor: "abècd\nsecond".len(), end: 2, dragging:false };
        assert_eq!(selection.selected(), "ècd\nsecond");
    }
    #[test] fn pointer_uses_character_boundaries_and_clamps() {
        let f = Frame { source:"a".into(), text:"aè".into(), left:0,right:100,top:0,bottom:100,text_y:5,text_x:10,rows:vec![HitRow{edges:vec![(0,0),(1,8),(3,16)]}] };
        assert_eq!(f.point(11,5),Some(0));
        assert_eq!(f.point(22,5),Some(3));
        assert_eq!(f.point(0,99),Some(3));
    }
    #[test] fn history_clamps_and_latest_shows_last_lines() {
        assert_eq!(range(20, 5, 0),15..20);
        assert_eq!(range(20, 5, 3),12..17);
        assert_eq!(range(20, 5, 100),0..5);
        assert_eq!(range(2, 5, 100),0..2);
        assert_eq!(range(0, 5, 0),0..0);
    }
}
