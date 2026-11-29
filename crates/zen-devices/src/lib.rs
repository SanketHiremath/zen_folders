//! Mounted-volume discovery, live plug/unplug events and eject.
//!
//! Volumes are enumerated with `NSFileManager` + `NSURL` volume resource keys; mount and unmount
//! are detected by watching `/Volumes` with FSEvents, plus a slow poll that keeps free space fresh.

use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2_app_kit::NSWorkspace;
use objc2_foundation::{
    NSArray, NSDictionary, NSFileManager, NSNumber, NSString, NSURLResourceKey,
    NSVolumeEnumerationOptions, NSURL,
};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    /// Stable while mounted: the mount point.
    pub id: PathBuf,
    pub name: String,
    pub mount_point: PathBuf,
    pub total: u64,
    pub free: u64,
    pub removable: bool,
    pub ejectable: bool,
    pub internal: bool,
    pub read_only: bool,
    pub is_root: bool,
    /// e.g. "APFS", "ExFAT", "MS-DOS (FAT32)", "Windows NT File System (NTFS)".
    pub format: String,
}

impl Volume {
    /// Shown in the nav pane under "This Mac" and given an eject button.
    pub fn is_external(&self) -> bool {
        !self.is_root && (self.ejectable || self.removable || !self.internal)
    }
    pub fn used_fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.total.saturating_sub(self.free)) as f32 / self.total as f32
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceEvent {
    Appeared(Volume),
    Disappeared(PathBuf),
    /// Name, capacity or free space changed.
    Changed(Volume),
}

#[derive(Debug, thiserror::Error)]
pub enum EjectError {
    #[error("\"{name}\" is in use by {}", processes.join(", "))]
    Busy { name: String, processes: Vec<String> },
    #[error("{0}")]
    Failed(String),
}

fn keys() -> Retained<NSArray<NSURLResourceKey>> {
    // SAFETY: these are immutable `NSString` constants exported by Foundation.
    unsafe {
        NSArray::from_slice(&[
            NSURLVolumeLocalizedNameKey,
            NSURLVolumeTotalCapacityKey,
            NSURLVolumeAvailableCapacityKey,
            NSURLVolumeIsRemovableKey,
            NSURLVolumeIsEjectableKey,
            NSURLVolumeIsInternalKey,
            NSURLVolumeIsReadOnlyKey,
            NSURLVolumeIsRootFileSystemKey,
            NSURLVolumeLocalizedFormatDescriptionKey,
        ])
    }
}

use objc2_foundation::{
    NSURLVolumeAvailableCapacityKey, NSURLVolumeIsEjectableKey, NSURLVolumeIsInternalKey,
    NSURLVolumeIsReadOnlyKey, NSURLVolumeIsRemovableKey, NSURLVolumeIsRootFileSystemKey,
    NSURLVolumeLocalizedFormatDescriptionKey, NSURLVolumeLocalizedNameKey,
    NSURLVolumeTotalCapacityKey,
};

fn num(d: &NSDictionary<NSURLResourceKey, AnyObject>, k: &NSURLResourceKey) -> Option<Retained<NSNumber>> {
    d.objectForKey(k)?.downcast::<NSNumber>().ok()
}
fn flag(d: &NSDictionary<NSURLResourceKey, AnyObject>, k: &NSURLResourceKey) -> bool {
    num(d, k).is_some_and(|n| n.boolValue())
}
fn int(d: &NSDictionary<NSURLResourceKey, AnyObject>, k: &NSURLResourceKey) -> u64 {
    num(d, k).map_or(0, |n| n.longLongValue().max(0) as u64)
}
fn string(d: &NSDictionary<NSURLResourceKey, AnyObject>, k: &NSURLResourceKey) -> String {
    d.objectForKey(k)
        .and_then(|o| o.downcast::<NSString>().ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// Currently mounted, user-visible volumes: the startup disk first, then by name.
pub fn volumes() -> Vec<Volume> {
    autoreleasepool(|_| {
        let keys = keys();
        let fm = NSFileManager::defaultManager();
        let Some(urls) = fm.mountedVolumeURLsIncludingResourceValuesForKeys_options(
            Some(&keys),
            NSVolumeEnumerationOptions::SkipHiddenVolumes,
        ) else {
            return vec![];
        };
        let mut out: Vec<Volume> = urls.iter().filter_map(|u| volume_from_url(&u, &keys)).collect();
        out.sort_by(|a, b| b.is_root.cmp(&a.is_root).then(a.name.cmp(&b.name)));
        out
    })
}

fn volume_from_url(u: &NSURL, keys: &NSArray<NSURLResourceKey>) -> Option<Volume> {
    let path = PathBuf::from(u.path()?.to_string());
    let d = u.resourceValuesForKeys_error(keys).ok()?;
    // SAFETY: immutable Foundation key constants.
    let v = unsafe {
        Volume {
            id: path.clone(),
            name: string(&d, NSURLVolumeLocalizedNameKey),
            mount_point: path,
            total: int(&d, NSURLVolumeTotalCapacityKey),
            free: int(&d, NSURLVolumeAvailableCapacityKey),
            removable: flag(&d, NSURLVolumeIsRemovableKey),
            ejectable: flag(&d, NSURLVolumeIsEjectableKey),
            internal: flag(&d, NSURLVolumeIsInternalKey),
            read_only: flag(&d, NSURLVolumeIsReadOnlyKey),
            is_root: flag(&d, NSURLVolumeIsRootFileSystemKey),
            format: string(&d, NSURLVolumeLocalizedFormatDescriptionKey),
        }
    };
    Some(v)
}

/// Unmounts and ejects the volume at `mount_point`.
pub fn eject(mount_point: &Path) -> Result<(), EjectError> {
    let name = mount_point
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let res = autoreleasepool(|_| {
        let s = mount_point.to_str().ok_or_else(|| EjectError::Failed("invalid path".into()))?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(s));
        NSWorkspace::sharedWorkspace()
            .unmountAndEjectDeviceAtURL_error(&url)
            .map_err(|e| EjectError::Failed(e.localizedDescription().to_string()))
    });
    match res {
        Ok(()) => Ok(()),
        Err(e) => {
            let processes = busy_processes(mount_point);
            if processes.is_empty() {
                Err(e)
            } else {
                Err(EjectError::Busy { name, processes })
            }
        }
    }
}

/// Names of processes holding files open on the filesystem mounted at `mount_point`.
pub fn busy_processes(mount_point: &Path) -> Vec<String> {
    let Ok(out) = Command::new("/usr/sbin/lsof")
        .args(["-Fc", "+f", "--"])
        .arg(mount_point)
        .output()
    else {
        return vec![];
    };
    let mut names: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.strip_prefix('c'))
        .map(str::to_owned)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Computes events turning `old` into `new`.
pub fn diff(old: &[Volume], new: &[Volume]) -> Vec<DeviceEvent> {
    let mut ev = Vec::new();
    for o in old {
        if !new.iter().any(|n| n.id == o.id) {
            ev.push(DeviceEvent::Disappeared(o.id.clone()));
        }
    }
    for n in new {
        match old.iter().find(|o| o.id == n.id) {
            None => ev.push(DeviceEvent::Appeared(n.clone())),
            Some(o) if o != n => ev.push(DeviceEvent::Changed(n.clone())),
            Some(_) => {}
        }
    }
    ev
}

/// Delivers [`DeviceEvent`]s until dropped.
pub struct DeviceMonitor {
    stop: Arc<AtomicBool>,
    _watch: Option<zen_watch::WatchHandle>,
}

impl DeviceMonitor {
    /// Starts monitoring. Returns the initial volume list; later changes go to `sink`
    /// (called from a background thread).
    pub fn start(
        sink: impl Fn(Vec<DeviceEvent>) + Send + Sync + 'static,
    ) -> (Self, Vec<Volume>) {
        let initial = volumes();
        let state = Arc::new(Mutex::new(initial.clone()));
        let sink = Arc::new(sink);
        let refresh = {
            let state = state.clone();
            let sink = sink.clone();
            move || {
                let now = volumes();
                let Ok(mut prev) = state.lock() else { return };
                let ev = diff(&prev, &now);
                *prev = now;
                drop(prev);
                if !ev.is_empty() {
                    sink(ev);
                }
            }
        };
        let r1 = refresh.clone();
        let watch = zen_watch::watch(Path::new("/Volumes"), move |_| {
            // Mount points appear a moment before the volume is fully registered.
            r1();
            std::thread::sleep(Duration::from_millis(400));
            r1();
        })
        .ok();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let _ = std::thread::Builder::new().name("zen-devices-poll".into()).spawn(move || {
            while !stop2.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(3));
                refresh();
            }
        });
        (Self { stop, _watch: watch }, initial)
    }
}

impl Drop for DeviceMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_root_volume_first() {
        let v = volumes();
        assert!(!v.is_empty());
        assert!(v[0].is_root, "{v:?}");
        assert!(v[0].total > 0);
        assert!(!v[0].is_external());
    }

    #[test]
    fn diff_detects_changes() {
        let mut a = volumes();
        a.truncate(1);
        let mut usb = a[0].clone();
        usb.id = "/Volumes/USB".into();
        usb.is_root = false;
        let b = vec![a[0].clone(), usb.clone()];
        assert_eq!(diff(&a, &b), vec![DeviceEvent::Appeared(usb.clone())]);
        assert_eq!(diff(&b, &a), vec![DeviceEvent::Disappeared(usb.id.clone())]);
        let mut fuller = usb.clone();
        fuller.free -= 1;
        assert_eq!(diff(&[usb], &[fuller.clone()]), vec![DeviceEvent::Changed(fuller)]);
    }

    /// Attaches a real disk image and checks plug/unplug + eject end-to-end.
    /// Run with `cargo test -p zen-devices -- --ignored`.
    #[test]
    #[ignore]
    fn dmg_appears_and_ejects() {
        let t = tempfile::tempdir().unwrap();
        let img = t.path().join("zen-test.dmg");
        let ok = Command::new("hdiutil")
            .args(["create", "-size", "8m", "-fs", "ExFAT", "-volname", "ZENTEST", "-quiet"])
            .arg(&img)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let events = Arc::new(Mutex::new(Vec::new()));
        let e2 = events.clone();
        let (_mon, _initial) = DeviceMonitor::start(move |ev| e2.lock().unwrap().extend(ev));
        assert!(Command::new("hdiutil").args(["attach", "-quiet"]).arg(&img).status().unwrap().success());

        let mount = PathBuf::from("/Volumes/ZENTEST");
        let wait = |pred: &dyn Fn(&[DeviceEvent]) -> bool| {
            for _ in 0..100 {
                if pred(&events.lock().unwrap()) {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            false
        };
        assert!(wait(&|ev| ev.iter().any(|e| matches!(e, DeviceEvent::Appeared(v) if v.id == mount && v.is_external()))));
        eject(&mount).unwrap();
        assert!(wait(&|ev| ev.iter().any(|e| matches!(e, DeviceEvent::Disappeared(id) if *id == mount))));
    }
}
