//! `find`: search the elements of one window or of every window.

use deskhawk_core::{
    Element, Error, ErrorCode, FindHit, Found, Query, Result, Unread, WindowInfo, WindowSel,
};
pub(crate) use deskhawk_scene::rank::match_rank;
use deskhawk_scene::rank::{sort_key, SortKey};

use crate::engine::{lock, Engine};

impl Engine {
    pub fn search(&self, query: &Query, max: usize) -> Result<Found> {
        let windows = self.query_windows(query)?;
        let all = matches!(query.window, WindowSel::All);
        // Up to four windows at a time, each under its own deadline. One that
        // cannot be read is named in the answer.
        // Every app is asked for its full tree before one is waited for,
        // so all of them build theirs in the same time.
        let show = |info: &WindowInfo| {
            if all && info.minimized {
                return Err(Error::unsupported(
                    "it is minimized; name the window to search it",
                ));
            }
            self.ensure_shown(info).map(|_| ())
        };
        let show = &show;
        let mut reads: Vec<Result<()>> = windows
            .chunks(4)
            .flat_map(|chunk| {
                std::thread::scope(|scope| {
                    let read = |info| scope.spawn(move || show(info));
                    let reads: Vec<_> = chunk.iter().map(read).collect();
                    let ended = || Err(Error::os("the read ended early"));
                    let join = |read: std::thread::ScopedJoinHandle<'_, Result<()>>| {
                        read.join().unwrap_or_else(|_| ended())
                    };
                    reads.into_iter().map(join).collect::<Vec<_>>()
                })
            })
            .collect();
        // One named window: a failure to read it is the caller's answer.
        if let (false, Some(Err(e))) = (all, reads.first()) {
            return Err(e.clone());
        }
        // Their app builds its full tree and does not answer.
        let mut unknown: Vec<bool> = Vec::with_capacity(windows.len());
        // Known before one is waited for: another window of an app that is
        // ready by then has to be read again too.
        let builds = |info: &WindowInfo| {
            self.waker.pending(info.pid) || self.waker.building(info.pid).is_some()
        };
        let builds: Vec<bool> = windows.iter().map(builds).collect();
        for ((info, read), builds) in windows.iter().zip(&mut reads).zip(builds) {
            let awaited = match read {
                Ok(()) => self.whole(info, builds),
                Err(_) => Ok(true),
            };
            unknown.push(matches!(awaited, Ok(false)));
            if let Err(e) = awaited {
                if !all {
                    return Err(e);
                }
                *read = Err(e);
            }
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
                if unknown[order] {
                    unread.push(Unread::new(info, building()));
                } else if model.late {
                    let why = "the app did not answer for all of it in time";
                    unread.push(Unread::new(info, Error::timeout(why)));
                } else if model.truncated {
                    unread.push(Unread::new(info, Error::cut_read()));
                }
                for (position, e) in model.elements.iter().enumerate() {
                    if let Some(rank) = match_rank(e, &needle, role.as_deref()) {
                        hits.push((sort_key(rank, e, order, position), order, e.clone()));
                    }
                }
            }
        }
        if !all && unknown.contains(&true) && hits.is_empty() {
            return Err(building());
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

    /// Wait for the full tree of this window's app if it was building one.
    /// False when it did not answer, so that nobody knows what is in it.
    fn whole(&self, info: &WindowInfo, builds: bool) -> Result<bool> {
        let read = self.await_full_tree(info, None)?.is_some();
        if !builds || read || self.stopped().is_some() {
            return Ok(true);
        }
        // It can answer by now, or have answered another reader.
        match self.refresh(info) {
            Ok(_) => Ok(!self.waker.pending(info.pid)),
            Err(e) if e.code == ErrorCode::Timeout => Ok(false),
            Err(e) => Err(e),
        }
    }
}

fn building() -> Error {
    Error::timeout(
        "the app is building its full list of controls and did not answer, so it is not known whether this is there",
    )
}
