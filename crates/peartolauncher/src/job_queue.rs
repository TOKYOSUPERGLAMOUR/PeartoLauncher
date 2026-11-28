//! Unlimited parallel model downloads; installers retain shared-resource barriers.
use std::collections::VecDeque;

pub const MAX_INSTALLERS: usize = 2;
pub const LLAMA_RUNTIME: &str = "llama-cpp-cuda-dflash2";

/// Managed agents share one llama.cpp runtime, installed before either agent.
pub fn agent_runtime(id: &str) -> Option<&'static str> {
    match id {
        "deepseek-harness" | "atomic-agent" | "llm-wiki" | "bolt-diy" | "n8n" => Some(LLAMA_RUNTIME),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { File, Installer, Exclusive }

pub fn installer_kind(id: &str) -> Kind {
    // These recipes fetch another entry's files, use shared model folders,
    // or manage shared agent state. Never overlap them with another worker.
    match id {
        "clm" | "minimax-h3-synctile" | "qwen3-tts" | "transcribr" | "minicpm-ocr"
        | "deepseek-harness" | "atomic-agent" | "llm-wiki" | "bolt-diy" | "n8n" | "browser-use"
            => Kind::Exclusive,
        _ => Kind::Installer,
    }
}

// None means a finished/stale queue entry. Active slots are counted even while
// cancelling, verifying hashes or waiting for an installer subprocess to exit.
pub fn take_ready(
    pending: &mut VecDeque<usize>,
    active: Vec<Kind>,
    mut queued_kind: impl FnMut(usize) -> Option<Kind>,
) -> Vec<usize> {
    let mut ready = Vec::new();
    let mut pos = 0;
    let mut active_count = active.len();
    let mut installers = active.iter().filter(|&&k| k == Kind::Installer).count();
    let exclusive_active = active.contains(&Kind::Exclusive);
    while pos < pending.len() {
        let id = pending[pos];
        let Some(kind) = queued_kind(id) else { pending.remove(pos); continue; };
        if exclusive_active { break; }
        if kind == Kind::Exclusive {
            if active_count == 0 {
                pending.remove(pos);
                ready.push(id);
            }
            // Barrier: do not continually admit newer work ahead of this job.
            break;
        }
        if kind == Kind::Installer && installers >= MAX_INSTALLERS {
            pos += 1;
            continue;
        }
        pending.remove(pos);
        active_count += 1;
        if kind == Kind::Installer { installers += 1; }
        ready.push(id);
    }
    ready
}

#[cfg(test)]
mod tests {
    use super::*;
    use Kind::*;
    fn run(p: &mut VecDeque<usize>, a: Vec<Kind>, k: &[Kind]) -> Vec<usize> {
        take_ready(p, a, |i| k.get(i).copied())
    }
    #[test]
    fn all_files_start_without_a_fixed_cap() {
        let kinds = [File; 128];
        let mut p: VecDeque<_> = (0..128).collect();
        assert_eq!(run(&mut p, vec![], &kinds), (0..128).collect::<Vec<_>>());
        assert!(p.is_empty());
    }
    #[test]
    fn new_downloads_start_while_others_are_active() {
        let kinds = [File; 20];
        let mut p: VecDeque<_> = (10..20).collect();
        assert_eq!(run(&mut p, vec![File; 10], &kinds), (10..20).collect::<Vec<_>>());
        assert!(p.is_empty());
    }
    #[test]
    fn two_installers_do_not_limit_model_downloads() {
        let kinds = [Installer, Installer, Installer, File, File, File, File, File];
        let mut p = VecDeque::from([0,1,2,3,4,5,6,7]);
        assert_eq!(run(&mut p, vec![], &kinds), vec![0,1,3,4,5,6,7]);
        assert_eq!(p, VecDeque::from([2]));
        assert_eq!(run(&mut p, vec![Installer,File], &kinds), vec![2]);
    }
    #[test]
    fn exclusive_waits_and_prevents_newer_jobs_from_starving_it() {
        let kinds = [File, Exclusive, File];
        let mut p = VecDeque::from([0,1,2]);
        assert_eq!(run(&mut p, vec![], &kinds), vec![0]);
        assert!(run(&mut p, vec![File], &kinds).is_empty());
        assert_eq!(run(&mut p, vec![], &kinds), vec![1]);
        assert!(run(&mut p, vec![Exclusive], &kinds).is_empty());
        assert_eq!(run(&mut p, vec![], &kinds), vec![2]);
    }
    #[test]
    fn agents_wait_for_shared_runtime_and_each_other() {
        for id in ["deepseek-harness", "atomic-agent", "llm-wiki", "bolt-diy", "n8n"] {
            assert_eq!(agent_runtime(id), Some(LLAMA_RUNTIME));
            assert_eq!(installer_kind(id), Exclusive);
        }
        assert_eq!(agent_runtime(LLAMA_RUNTIME), None);
        let kinds = [installer_kind(LLAMA_RUNTIME), installer_kind("deepseek-harness"), installer_kind("atomic-agent")];
        let mut p = VecDeque::from([0,1,2]);
        assert!(run(&mut p, vec![Installer,Installer], &kinds).is_empty());
        assert_eq!(run(&mut p, vec![], &kinds), vec![0]);
        assert!(run(&mut p, vec![Installer], &kinds).is_empty());
        assert_eq!(run(&mut p, vec![], &kinds), vec![1]);
        assert!(run(&mut p, vec![Exclusive], &kinds).is_empty());
        assert_eq!(run(&mut p, vec![], &kinds), vec![2]);
    }
    #[test]
    fn stale_entries_are_skipped_and_special_recipes_protected() {
        let mut p = VecDeque::from([99,0,1]);
        assert_eq!(run(&mut p, vec![], &[File,File]), vec![0,1]);
        assert!(p.is_empty());
        for id in ["clm", "minimax-h3-synctile", "qwen3-tts", "transcribr", "minicpm-ocr", "atomic-agent"] {
            assert_eq!(installer_kind(id), Exclusive);
        }
        assert_eq!(installer_kind("kimodo"), Installer);
    }
}
