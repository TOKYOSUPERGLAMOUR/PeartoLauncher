//! Short paths for child processes. Profiles and file operations use the real Data paths.
use std::{
    collections::HashMap,
    fs,
    os::windows::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
};
use windows_sys::Win32::{
    Foundation::ERROR_FILE_NOT_FOUND,
    Storage::FileSystem::{
        DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH,
        DDD_REMOVE_DEFINITION, DefineDosDeviceW, GetLogicalDrives, QueryDosDeviceW,
    },
};

// Leave room for dependency paths below the installation and the classic Win32 limit.
const ROOT_BUDGET: usize = 96;
static ACTIVE: LazyLock<Mutex<HashMap<PathBuf, Weak<ShortRoot>>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub(crate) struct ShortRoot {
    base: PathBuf,
    drive: PathBuf,
    device: [u16; 3],
    target: Vec<u16>,
}

impl ShortRoot {
    pub(crate) fn acquire(base: &Path) -> Option<Arc<Self>> {
        if base.as_os_str().encode_wide().count() < ROOT_BUDGET { return None; }
        let mut active = ACTIVE.lock().ok()?;
        if let Some(existing) = active.get(base).and_then(Weak::upgrade)
            && existing.matches_target()
        {
            return Some(existing);
        }
        let mapping = Arc::new(Self::map(base)?);
        active.retain(|_, handle| handle.strong_count() != 0);
        active.insert(base.to_owned(), Arc::downgrade(&mapping));
        Some(mapping)
    }

    fn map(base: &Path) -> Option<Self> {
        let canonical = fs::canonicalize(base).ok()?;
        let name: Vec<_> = canonical.as_os_str().encode_wide().collect();
        let name = name.strip_prefix(&[92, 92, 63, 92]).unwrap_or(&name);
        // A DOS device mapping here is only used for a normal local volume.
        if !matches!(name, [_, 58, 92, ..]) { return None; }
        let mut target = vec![92, 63, 63, 92]; // \??\C:\...
        target.extend_from_slice(name);
        target.push(0);
        let drives = unsafe { GetLogicalDrives() };
        if drives == 0 { return None; }
        for letter in (b'D'..=b'Z').rev() {
            if drives & (1 << (letter - b'A')) != 0 { continue; }
            let device = [u16::from(letter), 58, 0];
            let mut buffer = [0u16; 1024];
            if unsafe { QueryDosDeviceW(device.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) } != 0
                || std::io::Error::last_os_error().raw_os_error() != Some(ERROR_FILE_NOT_FOUND as i32)
            {
                continue;
            }
            // Windows refuses to replace a device that appeared after our check.
            if unsafe { DefineDosDeviceW(DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM,
                device.as_ptr(), target.as_ptr()) } == 0
            {
                continue;
            }
            let mapping = Self {
                base: base.to_owned(),
                drive: PathBuf::from(format!("{}:\\", char::from(letter))),
                device,
                target,
            };
            if mapping.matches_target() && mapping.drive.is_dir() { return Some(mapping); }
            return None;
        }
        None
    }

    fn matches_target(&self) -> bool {
        let mut buffer = vec![0u16; self.target.len() + 1024];
        let used = unsafe { QueryDosDeviceW(self.device.as_ptr(), buffer.as_mut_ptr(), buffer.len() as u32) };
        used != 0 && buffer.starts_with(&self.target)
    }

    pub(crate) fn path(&self, original: &Path) -> PathBuf {
        match original.strip_prefix(&self.base) {
            Ok(relative) if relative.components().all(|p| matches!(p, std::path::Component::Normal(_))) =>
                self.drive.join(relative),
            _ => original.to_owned(),
        }
    }
}

impl Drop for ShortRoot {
    fn drop(&mut self) {
        unsafe {
            DefineDosDeviceW(DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM
                | DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE,
                self.device.as_ptr(), self.target.as_ptr());
        }
    }
}

#[cfg(test)]
#[test]
fn short_root_opens_the_same_directory_and_releases_its_letter() {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("pearto-path-{stamp}-{}", "x".repeat(100)));
    let file = root.join("probe.txt");
    fs::create_dir(&root).unwrap();
    fs::write(&file, b"same file").unwrap();
    let first = ShortRoot::acquire(&root).expect("Private Windows drive letter unavailable");
    let second = ShortRoot::acquire(&root).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert!(first.path(&file).as_os_str().encode_wide().count() < 24);
    assert_eq!(fs::read(first.path(&file)).unwrap(), b"same file");
    let alias = first.path(&file);
    drop(first);
    assert!(alias.is_file());
    drop(second);
    assert!(!alias.is_file());
    assert!(file.is_file());
    fs::remove_file(file).unwrap();
    fs::remove_dir(root).unwrap();
}
