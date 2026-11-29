//! Native file icons rendered once per extension (or per path for apps/volumes) and cached.

use gpui::{App, Global, Image, ImageFormat};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zen_core::{Entry, EntryKind};

/// Render size in pixels (2x the largest common display size keeps icons crisp on Retina).
const PX: f64 = 128.0;

#[derive(Clone, Debug, Hash, PartialEq, Eq)]
pub enum IconKey {
    Ext(String),
    Folder,
    Path(PathBuf),
}

impl IconKey {
    pub fn for_entry(dir: &Path, e: &Entry) -> Self {
        match e.kind {
            EntryKind::Dir => IconKey::Folder,
            EntryKind::Package => IconKey::Path(dir.join(e.name.as_str())),
            EntryKind::File => IconKey::Ext(e.ext.to_string()),
        }
    }
}

#[derive(Default)]
pub struct IconCache {
    images: HashMap<IconKey, Option<Arc<Image>>>,
    pending: HashSet<IconKey>,
}

impl Global for IconCache {}

fn to_image(png: Option<Vec<u8>>) -> Option<Arc<Image>> {
    png.map(|b| Arc::new(Image::from_bytes(ImageFormat::Png, b)))
}

/// Returns the icon if ready. Extension icons render synchronously (cheap, shared); per-path
/// icons render on a background thread and trigger a window refresh when done.
pub fn icon(key: &IconKey, cx: &mut App) -> Option<Arc<Image>> {
    if let Some(img) = cx.global::<IconCache>().images.get(key) {
        return img.clone();
    }
    match key {
        IconKey::Ext(ext) => {
            let img = to_image(zen_mac::icon_png_for_ext(ext, PX));
            cx.global_mut::<IconCache>().images.insert(key.clone(), img.clone());
            img
        }
        IconKey::Folder => {
            let img = to_image(zen_mac::icon_png_for_ext("/folder", PX));
            cx.global_mut::<IconCache>().images.insert(key.clone(), img.clone());
            img
        }
        IconKey::Path(p) => {
            if cx.global_mut::<IconCache>().pending.insert(key.clone()) {
                let p = p.clone();
                let key = key.clone();
                let task = cx.background_executor().spawn(async move { zen_mac::icon_png_for_path(&p, PX) });
                cx.spawn(async move |cx| {
                    let png = task.await;
                    let _ = cx.update(|cx| {
                        let c = cx.global_mut::<IconCache>();
                        c.pending.remove(&key);
                        c.images.insert(key, to_image(png));
                        cx.refresh_windows();
                    });
                })
                .detach();
            }
            None
        }
    }
}
