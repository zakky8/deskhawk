//! `find`: search the elements of one window or of every window.

use deskhawk_core::{Element, Error, FindHit, Found, Query, Result, Unread, WindowSel};
pub(crate) use deskhawk_scene::rank::match_rank;
use deskhawk_scene::rank::{sort_key, SortKey};

use crate::engine::{answered, lock, Engine};

impl Engine {
    pub fn search(&self, query: &Query, max: usize) -> Result<Found> {
        let windows = self.query_windows(query)?;
        let all = matches!(query.window, WindowSel::All);
        // Up to four windows at a time, each under its own deadline. One that
        // cannot be read is named in the answer.
        let reads: Vec<Result<()>> = windows
            .chunks(4)
            .flat_map(|chunk| {
                std::thread::scope(|scope| {
                    let read = |info| scope.spawn(move || self.ensure_current(info).map(|_| ()));
                    let reads: Vec<_> = chunk.iter().map(read).collect();
                    let ended = || Err(Error::os("the read ended early"));
                    let join = |read: std::thread::ScopedJoinHandle<'_, Result<()>>| {
                        read.join().unwrap_or_else(|_| ended())
                    };
                    reads.into_iter().map(join).collect::<Vec<_>>()
                })
            })
            .collect();
        if let (false, Some(Err(e))) = (all, reads.first()) {
            // One named window: a failure to read it is the caller's answer.
            return Err(e.clone());
        }

        let needle = query.text.to_lowercase();
        let role = query.role.as_deref().map(str::to_lowercase);
        // (sort key, index of the window, element)
        let mut hits: Vec<(SortKey, usize, Element)> = Vec::new();
        let mut unread: Vec<Unread> = Vec::new();
        {
            let scene = lock(&self.scene);
            for (order, (info, read)) in windows.iter().zip(&reads).enumerate() {
                if let Err(e) = read {
                    if !e.says_gone() {
                        unread.push(Unread::new(info, e.clone()));
                    }
                    continue;
                }
                let Some(model) = scene.models.get(&info.id) else {
                    continue;
                };
                if model.truncated {
                    unread.push(Unread::new(info, Error::cut_read()));
                }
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
        for (order, (info, read)) in windows.iter().zip(&reads).enumerate() {
            if read.is_err() {
                continue;
            }
            let items = match self.picture_items(info.id, !all) {
                Ok(items) => items,
                Err(e) => {
                    unread.push(Unread::new(info, e));
                    continue;
                }
            };
            for (position, e) in items.into_iter().enumerate() {
                if let Some(rank) = match_rank(&e, &needle, role.as_deref()) {
                    hits.push((sort_key(rank, &e, order, position), order, e));
                }
            }
        }
        // A window that shows no match has to answer before that counts.
        for (order, (info, read)) in windows.iter().zip(&reads).enumerate() {
            if read.is_err() || hits.iter().any(|hit| hit.1 == order) {
                continue;
            }
            match answered(info) {
                Err(e) if !all => return Err(e),
                Err(e) if !e.says_gone() => unread.push(Unread::new(info, e)),
                _ => {}
            }
        }
        hits.sort_by_key(|hit| hit.0);
        hits.truncate(max);
        let hits = hits
            .into_iter()
            .map(|(_, order, element)| FindHit {
                window: windows[order].clone(),
                element,
            })
            .collect();
        Ok(Found { hits, unread })
    }
}
