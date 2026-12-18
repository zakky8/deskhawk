//! `find`: search the elements of one window or of every window.

use deskhawk_core::{Element, FindHit, Query, Result, WindowSel};
pub(crate) use deskhawk_scene::rank::match_rank;
use deskhawk_scene::rank::{sort_key, SortKey};

use crate::engine::{lock, Engine};

impl Engine {
    pub fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        let windows = self.query_windows(query)?;
        let all = matches!(query.window, WindowSel::All);
        if all {
            // Read up to four windows at a time, each under its own
            // deadline. A window that does not answer is skipped.
            for chunk in windows.chunks(4) {
                std::thread::scope(|scope| {
                    for info in chunk {
                        scope.spawn(move || {
                            let _ = self.ensure_current(info);
                        });
                    }
                });
            }
        } else if let Some(info) = windows.first() {
            // One named window: a failure to read it is the caller's answer.
            self.ensure_current(info)?;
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
        // What the picture shows, for windows whose tree says nothing. One
        // named window starts being read that way here; a search of every
        // window looks only at those already read.
        for (order, info) in windows.iter().enumerate() {
            for (position, e) in self.picture_items(info.id, !all).into_iter().enumerate() {
                if let Some(rank) = match_rank(&e, &needle, role.as_deref()) {
                    hits.push((sort_key(rank, &e, order, position), order, e));
                }
            }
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
