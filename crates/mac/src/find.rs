//! `find`: search the elements of one window or of every window.

use deskhawk_core::{Element, Error, ErrorCode, FindHit, Query, Result, WindowInfo, WindowSel};
pub(crate) use deskhawk_scene::rank::match_rank;
use deskhawk_scene::rank::{sort_key, SortKey};

use crate::engine::{lock, Engine};

impl Engine {
    pub fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        let windows = self.query_windows(query)?;
        let all = matches!(query.window, WindowSel::All);
        // The app builds its full tree and does not answer.
        let mut unknown = false;
        if all {
            // Read up to four windows at a time, each under its own
            // deadline. A window that does not answer is skipped.
            // Every app is asked for its full tree before one is waited for,
            // so all of them build theirs in the same time.
            for chunk in windows.chunks(4) {
                std::thread::scope(|scope| {
                    for info in chunk {
                        scope.spawn(move || {
                            let _ = self.ensure_shown(info);
                        });
                    }
                });
            }
            let building = |info: &&WindowInfo| self.waker.building(info.pid).is_some();
            let slow: Vec<&WindowInfo> = windows.iter().filter(building).collect();
            for info in slow {
                // Another window of an app that is ready by now.
                if matches!(self.await_full_tree(info, None), Ok(None)) {
                    let _ = self.refresh(info);
                }
            }
        } else if let Some(info) = windows.first() {
            // One named window: a failure to read it is the caller's answer.
            self.ensure_shown(info)?;
            let building = self.waker.building(info.pid).is_some();
            let read = self.await_full_tree(info, None)?.is_some();
            if building && !read && self.stopped().is_none() {
                // It can answer by now, or have answered another reader.
                match self.refresh(info) {
                    Ok(_) => {}
                    Err(e) if e.code == ErrorCode::Timeout => unknown = true,
                    Err(e) => return Err(e),
                }
            }
        }

        let needle = query.text.to_lowercase();
        let role = query.role.as_deref().map(str::to_lowercase);
        // (sort key, index of the window, element)
        let mut hits: Vec<(SortKey, usize, Element)> = Vec::new();
        {
            let scene = lock(&self.scene);
            for (order, info) in windows.iter().enumerate() {
                let Some(model) = scene.models.get(&info.id) else {
                    continue;
                };
                for (position, e) in model.elements.iter().enumerate() {
                    if let Some(rank) = match_rank(e, &needle, role.as_deref()) {
                        hits.push((sort_key(rank, e, order, position), order, e.clone()));
                    }
                }
            }
        }
        if unknown && hits.is_empty() {
            return Err(Error::timeout(
                "the app is building its full list of controls and did not answer, so it is not known whether this is there",
            ));
        }
        hits.sort_by_key(|hit| hit.0);
        hits.truncate(max);
        Ok(hits
            .into_iter()
            .map(|(_, order, element)| FindHit {
                window: windows[order].clone(),
                element,
            })
            .collect::<Vec<FindHit>>())
    }
}
