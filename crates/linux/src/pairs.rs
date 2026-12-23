//! Which X window is each accessibility frame?
//!
//! AT-SPI does not say, so the two lists are joined on what they share: the
//! process, the place on the screen and the title. A wrong pair would send a
//! step to another window than the one that was read, even to one outside the
//! app limit. So a pair is sure only where neither side has a second choice.
//! What two lists told for sure is kept: two windows that were told apart can
//! look the same later, and a minimized one can lose its name. One list is
//! not enough: something can change between the reading of its two sides.
//!
//! A frame that cannot be told for sure is given one of the X windows that it
//! could be. A step that needs its X window is refused then. But some apps do
//! not know where on the screen their windows are, and with what such a frame
//! says of itself the list would show the app where another one is.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use deskhawk_core::Rect;

use crate::system::Handle;
use crate::winlog::XWin;

/// A top-level object of an app, as AT-SPI describes it.
#[derive(Clone, Copy, Debug)]
pub struct Seen<'a> {
    pub handle: &'a Handle,
    pub pid: u32,
    pub title: &'a str,
    /// Some toolkits count what the window manager puts around a window
    /// (GTK 3), some do not (Qt).
    pub rect: Rect,
    /// On the screen or minimized, by its own word. An app can keep the
    /// objects of windows that are closed (Qt does), and one made with Qt
    /// says of a minimized window that it does not show.
    pub shows: bool,
    /// Minimized, by its own word.
    pub minimized: bool,
    /// Has the focus, by its own word.
    pub active: bool,
    /// All this is from before the app stopped answering.
    pub old: bool,
}

impl Seen<'_> {
    fn same_process(&self, x: &XWin) -> bool {
        self.pid != 0 && self.pid == x.pid
    }

    /// Does it say where on the screen it is? A frame at 0,0 may be one that
    /// does not know.
    fn says_where(&self) -> bool {
        (self.rect.x, self.rect.y) != (0, 0) && !self.rect.is_empty()
    }

    /// Does the app say it is where this X window is?
    pub fn same_place(&self, x: &XWin) -> bool {
        self.says_where() && (self.rect == x.rect || self.rect == x.frame)
    }

    fn same_size(&self, x: &XWin) -> bool {
        let size = |r: &Rect| (r.w, r.h);
        !self.rect.is_empty()
            && (size(&self.rect) == size(&x.rect) || size(&self.rect) == size(&x.frame))
    }

    fn same_title(&self, x: &XWin) -> bool {
        !self.title.is_empty() && self.title == x.title
    }

    /// Is one title a part of the other? Some toolkits add the name of the
    /// app to the one the window manager gets, and a browser puts between the
    /// two what its page does, in the one it tells AT-SPI. `None` when one is
    /// missing.
    fn like_title(&self, x: &XWin) -> Option<bool> {
        let both = !self.title.is_empty() && !x.title.is_empty();
        let mut told = self.title.split(" - ");
        let mut parts = x.title.split(" - ");
        both.then(|| {
            x.title.contains(self.title)
                || self.title.contains(&x.title)
                || parts.all(|part| told.any(|t| t == part))
        })
    }
}

/// What a frame was joined with: an X window, as a place in the list, that no
/// other frame has.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Pair {
    /// There is none that it could be.
    #[default]
    NoWindow,
    /// It can only be this one.
    Sure(usize),
    /// This is the active window, and of the frames that it could be only
    /// this one says that it has the focus. True for as long as the window
    /// stays active.
    WhileActive(usize),
    /// It could be another one as well. Good for telling where the app has
    /// its windows, and for nothing else: two can have each other's.
    Guess(usize),
}

impl Pair {
    pub fn window(self) -> Option<usize> {
        match self {
            Pair::NoWindow => None,
            Pair::Sure(at) | Pair::WhileActive(at) | Pair::Guess(at) => Some(at),
        }
    }

    /// Can the place be that of another window? Also where the frame says
    /// that it is there: two can lie one on the other. One that has no X
    /// window is where it says it is, if it knows. Where nothing is listed,
    /// as without a window manager, its word is all there is.
    pub fn place_is_a_guess(self, frame: &Seen<'_>, wins: &[XWin]) -> bool {
        match self {
            Pair::NoWindow => !wins.is_empty() && !frame.says_where(),
            Pair::Sure(_) | Pair::WhileActive(_) => false,
            Pair::Guess(_) => true,
        }
    }

    /// The X window whose clicks count as the frame's own. One that is only
    /// guessed has to be of the same program.
    pub fn for_clicks(self, frame: &Seen<'_>, wins: &[XWin]) -> Option<usize> {
        let guess = matches!(self, Pair::Guess(_));
        self.window()
            .filter(|at| !guess || frame.same_process(&wins[*at]))
    }
}

/// Which of the frames have the focus: the one with the active window. Where
/// that is none of theirs, as with a program that AT-SPI does not list, a
/// frame counts by its own word, but not one that has another X window or
/// whose app stopped answering, and not where it is known whose window the
/// active one is.
pub fn with_focus(frames: &[Seen<'_>], pairs: &[Pair], wins: &[XWin], active: u32) -> Vec<bool> {
    let at = wins.iter().position(|x| x.xid == active);
    let its = |pair: &Pair| at.is_some() && pair.window() == at;
    let has_it = pairs.iter().position(its);
    let can_be = at.is_none_or(|at| is_unknown(&wins[at], frames));
    let own_word = |(frame, pair): (&Seen<'_>, &Pair)| {
        let free = active == 0 || *pair == Pair::NoWindow;
        frame.active && !frame.old && free && can_be
    };
    match has_it {
        Some(one) => (0..frames.len()).map(|i| i == one).collect(),
        None => frames.iter().zip(pairs).map(own_word).collect(),
    }
}

/// Does everything that is known speak for a frame and an X window being the
/// same?
type Fits = fn(&Seen<'_>, &XWin) -> bool;

/// What makes a pair within one process that is kept, the strongest first.
const SURE: [Fits; 5] = [
    |f, x| f.shows && f.same_process(x) && f.same_title(x) && f.same_place(x),
    |f, x| f.shows && f.same_process(x) && f.same_place(x),
    |f, x| f.minimized && x.hidden && f.same_process(x) && f.same_title(x),
    |f, x| f.shows && f.same_process(x) && f.same_title(x),
    |f, x| f.shows && f.same_process(x) && f.like_title(x) == Some(true),
];

/// The same for an app in a sandbox. It reaches the accessibility bus through
/// a proxy, and the process AT-SPI knows it by never has a window.
const IN_SANDBOX: [Fits; 2] = [
    |f, x| f.shows && f.same_title(x) && f.same_place(x),
    |f, x| f.shows && f.same_title(x) && f.same_size(x),
];

/// What is left of one process. That rests on the other pairs alone, so it
/// is not kept. A frame that does not show can only be a minimized window.
const LEFT: Fits = |f, x| {
    let nothing_against = match (f.shows, f.like_title(x)) {
        (_, Some(false)) => false,
        (false, _) => x.hidden,
        (true, _) => f.rect.is_empty() || f.same_size(x),
    };
    f.same_process(x) && nothing_against
};

/// Which X windows a frame that is left could be, the likeliest first.
const COULD_BE: [Fits; 3] = [
    |f, x| f.same_process(x) && f.same_place(x),
    |f, x| f.same_process(x) && f.like_title(x) == Some(true),
    // One without a title that says where it is will be a popup, and those
    // are in no list of the window manager.
    |f, x| f.same_process(x) && !(f.title.is_empty() && f.says_where()),
];

/// An X window and the process it said it belongs to. The number of a window
/// that is gone can come back as another program's.
type Known = (u32, u32);

/// By this time an app has learned where the window manager put its windows.
const SETTLES: Duration = Duration::from_secs(1);

/// The X window that was told to be a frame's, and how far that is trusted.
#[derive(Clone, Copy, Debug)]
struct Kept {
    window: Known,
    trust: Trust,
}

#[derive(Clone, Copy, Debug)]
enum Trust {
    /// Told for the first time then, and `SETTLES` later not again yet.
    New(Instant),
    Settled,
    /// Since then the lists speak against it.
    Doubted(Instant),
}

/// What is remembered from one list to the next.
#[derive(Debug, Default)]
pub struct Pairs {
    /// The pairs that were told for sure.
    kept: HashMap<Handle, Kept>,
    /// What each frame had in the last list, so that two windows that cannot
    /// be told apart do not seem to trade places.
    last: HashMap<Handle, Known>,
    /// The processes that had an X window.
    had_one: HashSet<u32>,
}

impl Pairs {
    /// The X window of each of these frames, `wins` being the window
    /// manager's list, front first, and `active` its active window.
    pub fn join(&mut self, frames: &[Seen<'_>], wins: &[XWin], active: u32) -> Vec<Pair> {
        let told = wins.iter().map(|x| x.pid).filter(|pid| *pid != 0);
        self.had_one.extend(told);
        // One that has another process's window counted as an app in a
        // sandbox. Once a window of its own process was listed it is in none.
        let listed: HashMap<&Handle, u32> = frames.iter().map(|f| (f.handle, f.pid)).collect();
        let mut before = std::mem::take(&mut self.kept);
        before.retain(|handle, kept| {
            let own = listed.get(handle);
            own.is_some_and(|own| *own == kept.window.1 || !self.had_one.contains(own))
        });
        let mut round = Round {
            frames,
            wins,
            found: self.known(&before, frames, wins),
        };
        // An app that stopped answering may have closed its window and opened
        // the next one by now. Only the one that the frame had is still its.
        let last = std::mem::take(&mut self.last);
        let had = |f: &Seen<'_>, x: &XWin| {
            let x = (x.xid, x.pid);
            let kept = || before.get(f.handle).is_some_and(|kept| kept.window == x);
            !f.old || last.get(f.handle) == Some(&x) || kept()
        };
        for fits in SURE {
            round.pair_up(&fits);
        }
        // For one in a sandbox the title and the place, or at least the size,
        // have to agree, and the window must not belong to another app that
        // is known.
        let pids = frames.iter().map(|f| f.pid);
        let without: HashSet<u32> = pids.filter(|pid| !self.had_one.contains(pid)).collect();
        let unknown = |x: &XWin| is_unknown(x, frames);
        // An app made with Qt can add its name to the title that the window
        // manager gets. Where there is a window like that, the one with the
        // bare title can be another program's. A window with just the title
        // of a frame, this one or another, is no such window.
        let has_rival = |f: &Seen<'_>| {
            wins.iter().any(|x| {
                let exact = frames.iter().any(|other| other.same_title(x));
                unknown(x) && !exact && f.like_title(x) == Some(true)
            })
        };
        let in_sandbox = |f: &Seen<'_>, x: &XWin| {
            f.same_title(x) && without.contains(&f.pid) && unknown(x) && !has_rival(f) && had(f, x)
        };
        for fits in IN_SANDBOX {
            round.pair_up(&|f, x| in_sandbox(f, x) && fits(f, x));
        }
        self.keep(&before, &mut round);
        round.pair_up(&LEFT);
        // Only now: with less to choose from, a guess would look like the one
        // window that is left.
        for (found, f) in round.found.iter_mut().zip(frames) {
            found.take_if(|at| !had(f, &wins[*at]));
        }
        let sure = round.found.clone();

        let front = round.in_front(active);
        if let Some((i, at)) = front {
            round.found[i] = Some(at);
        }
        round.share_out(&|f, x| {
            let could_be = COULD_BE.iter().any(|fits| fits(f, x));
            last.get(f.handle) == Some(&(x.xid, x.pid)) && could_be
        });
        for fits in COULD_BE {
            round.share_out(&|f, x| had(f, x) && fits(f, x));
        }
        // By the title alone only where there is one of each. A frame is
        // listed where its window is and has the focus when that one has it,
        // and this one can be another program's.
        round.pair_up(&|f, x| f.shows && in_sandbox(f, x));

        let mut pairs = Vec::with_capacity(frames.len());
        for (i, frame) in frames.iter().enumerate() {
            let Some(at) = round.found[i] else {
                pairs.push(Pair::NoWindow);
                continue;
            };
            self.last
                .insert(frame.handle.clone(), (wins[at].xid, wins[at].pid));
            pairs.push(match front {
                _ if sure[i].is_some() => Pair::Sure(at),
                Some((front, _)) if front == i => Pair::WhileActive(at),
                _ => Pair::Guess(at),
            });
        }
        pairs
    }

    /// The X windows that the frames are known to have. What only one list
    /// told is not among them: windows open, close, get another title or trade
    /// places while its two sides are read, and then it can be wrong. So each
    /// list has to tell that anew, until one agrees after `SETTLES`.
    fn known(
        &mut self,
        before: &HashMap<Handle, Kept>,
        frames: &[Seen<'_>],
        wins: &[XWin],
    ) -> Vec<Option<usize>> {
        let mut known = vec![None; frames.len()];
        for (known, f) in known.iter_mut().zip(frames) {
            let Some(mut kept) = before.get(f.handle).copied() else {
                continue;
            };
            let own = wins.iter().position(|x| kept.window == (x.xid, x.pid));
            // An app that stopped answering says nothing new, and neither
            // does a minimized window.
            let tells = |at: &usize| !f.old && (f.shows || !wins[*at].hidden);
            if let Some(at) = own.filter(tells) {
                let Some(trust) = kept.trust.after(f, &wins[at], frames, wins) else {
                    continue;
                };
                kept.trust = trust;
            }
            // An app can keep the object of a window that it closed. The X
            // window that shows is then another one's.
            *known = own.filter(|at| f.shows || wins[*at].hidden);
            self.kept.insert(f.handle.clone(), kept);
        }
        known
    }

    /// Remember what was told for sure. An X window is one frame's alone, the
    /// one it was told to be last.
    fn keep(&mut self, before: &HashMap<Handle, Kept>, round: &mut Round<'_>) {
        let (frames, wins) = (round.frames, round.wins);
        for (found, frame) in round.found.iter_mut().zip(frames) {
            let Some(x) = found.and_then(|at| wins.get(at)) else {
                continue;
            };
            let window = (x.xid, x.pid);
            let told = before.get(frame.handle).and_then(|kept| match kept.trust {
                Trust::New(since) => Some((kept.window, since)),
                _ => None,
            });
            // Of two lists that tell different windows one is wrong.
            let is_there = |w: Known| wins.iter().any(|x| w == (x.xid, x.pid));
            if told.is_some_and(|(w, _)| w != window && is_there(w)) {
                *found = None;
            }
            // With a title of its own it can be a window that took the place
            // of this one while the two lists were read.
            let other = frame.like_title(x) == Some(false);
            let kept = self.kept.get(frame.handle).map(|kept| kept.window);
            if other || frame.old || kept == Some(window) {
                continue;
            }
            let trust = match told {
                Some((w, since)) if w == window && since.elapsed() >= SETTLES => Trust::Settled,
                Some((w, since)) if w == window => Trust::New(since),
                // The app says that it shows. Not every app tells when its
                // window is minimized, but this can also be one that just
                // closed, and the minimized window another one's.
                _ if x.hidden && !frame.minimized => continue,
                _ => Trust::New(Instant::now()),
            };
            self.kept.retain(|_, kept| kept.window != window);
            self.kept
                .insert(frame.handle.clone(), Kept { window, trust });
        }
    }
}

impl Trust {
    /// What a list that tells something of a frame and of its X window leaves
    /// of it. `None` when the two have to be told anew.
    fn after(self, f: &Seen<'_>, own: &XWin, frames: &[Seen<'_>], wins: &[XWin]) -> Option<Trust> {
        let rules: &[Fits] = if f.same_process(own) {
            &SURE
        } else if is_unknown(own, frames) {
            &IN_SANDBOX
        } else {
            return None;
        };
        let rank = |x: &XWin| {
            let first = rules.iter().position(|fits| fits(f, x));
            first.unwrap_or(rules.len())
        };
        let better = |x: &XWin| rank(x) < rank(own) && f.like_title(x) != Some(false);
        let against = !f.shows || wins.iter().any(better);
        let alone = wins.iter().filter(|x| rank(x) == rank(own)).count() == 1;
        match self {
            Trust::New(_) => None,
            Trust::Settled if against => Some(Trust::Doubted(Instant::now())),
            Trust::Doubted(_) if !against && alone => Some(Trust::Settled),
            Trust::Doubted(since) if since.elapsed() >= SETTLES => None,
            as_it_was => Some(as_it_was),
        }
    }
}

/// Does nothing tell which program this X window is of, or that it is one
/// outside a sandbox?
fn is_unknown(x: &XWin, frames: &[Seen<'_>]) -> bool {
    !x.at_home && !frames.iter().any(|f| f.same_process(x))
}

/// Two lists that are being joined.
struct Round<'a> {
    frames: &'a [Seen<'a>],
    wins: &'a [XWin],
    found: Vec<Option<usize>>,
}

impl Round<'_> {
    /// Join each frame that is left with the one X window left that fits,
    /// where that X window fits no other frame that is left.
    fn pair_up(&mut self, fits: &dyn Fn(&Seen<'_>, &XWin) -> bool) {
        let frames: Vec<usize> = (0..self.frames.len())
            .filter(|i| self.found[*i].is_none())
            .collect();
        let wins: Vec<usize> = (0..self.wins.len())
            .filter(|j| !self.found.contains(&Some(*j)))
            .collect();
        let fit = |i: usize, j: usize| fits(&self.frames[i], &self.wins[j]);
        let mut made = Vec::new();
        for i in &frames {
            let mut fitting = wins.iter().filter(|j| fit(*i, **j));
            let (Some(j), None) = (fitting.next(), fitting.next()) else {
                continue;
            };
            if frames.iter().filter(|other| fit(**other, *j)).count() == 1 {
                made.push((*i, *j));
            }
        }
        for (i, j) in made {
            self.found[i] = Some(j);
        }
    }

    /// The one frame left of the active window's process that says it has
    /// the focus, and that window.
    fn in_front(&self, active: u32) -> Option<(usize, usize)> {
        let at = self.wins.iter().position(|x| x.xid == active)?;
        let says_so = |i: &usize| {
            let frame = &self.frames[*i];
            let left = self.found[*i].is_none() && !frame.old;
            left && frame.active && frame.same_process(&self.wins[at])
        };
        let mut says_so = (0..self.frames.len()).filter(says_so);
        let (Some(i), None) = (says_so.next(), says_so.next()) else {
            return None;
        };
        (!self.found.contains(&Some(at))).then_some((i, at))
    }

    /// Give each frame that is left and shows the first X window left that
    /// fits.
    fn share_out(&mut self, fits: &dyn Fn(&Seen<'_>, &XWin) -> bool) {
        for (i, frame) in self.frames.iter().enumerate() {
            if self.found[i].is_some() || !frame.shows {
                continue;
            }
            let free = |at: &usize| !self.found.contains(&Some(*at));
            let mut left = (0..self.wins.len()).filter(free);
            self.found[i] = left.find(|at| fits(frame, &self.wins[*at]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An X window with a title bar of 20 and borders of 2 around it.
    fn xwin(xid: u32, pid: u32, title: &str, rect: Rect) -> XWin {
        XWin {
            xid,
            pid,
            title: title.to_string(),
            rect,
            frame: Rect::new(rect.x - 2, rect.y - 20, rect.w + 4, rect.h + 22),
            hidden: false,
            at_home: false,
        }
    }

    fn minimized(x: XWin) -> XWin {
        XWin { hidden: true, ..x }
    }

    /// The frames of one test, by the number of their object.
    struct Side {
        handles: Vec<Handle>,
        pairs: Pairs,
        /// Those that say they are minimized, and those that say they have
        /// the focus.
        minimized: &'static [usize],
        active: &'static [usize],
        /// The window manager's active window.
        in_front: u32,
        /// The apps stopped answering.
        old: bool,
    }

    impl Side {
        fn new() -> Self {
            Side {
                handles: (0..8)
                    .map(|n| Handle::new(":1.5", format!("/{n}")))
                    .collect(),
                pairs: Pairs::default(),
                minimized: &[],
                active: &[],
                in_front: 0,
                old: false,
            }
        }

        /// Which of the frames have the focus.
        fn focus(&mut self, frames: &[(usize, u32, &str, Rect, bool)], wins: &[XWin]) -> Vec<bool> {
            let pairs = self.all(frames, wins);
            let seen = self.seen(frames);
            with_focus(&seen, &pairs, wins, self.in_front)
        }

        /// The xid of what each of these frames (number, process, title,
        /// place, does it show) is for sure.
        fn join(
            &mut self,
            frames: &[(usize, u32, &str, Rect, bool)],
            wins: &[XWin],
        ) -> Vec<Option<u32>> {
            let all = self.all(frames, wins);
            all.iter()
                .map(|pair| match pair {
                    Pair::Sure(at) => Some(wins[*at].xid),
                    _ => None,
                })
                .collect()
        }

        fn pass(&mut self, time: Duration) {
            for kept in self.pairs.kept.values_mut() {
                if let Trust::New(since) | Trust::Doubted(since) = &mut kept.trust {
                    *since = since.checked_sub(time).unwrap();
                }
            }
        }

        /// The time passes that an app needs to settle.
        fn wait(&mut self) {
            self.pass(SETTLES);
        }

        /// Two lists that tell the same, the second after that time.
        fn settle(
            &mut self,
            frames: &[(usize, u32, &str, Rect, bool)],
            wins: &[XWin],
        ) -> Vec<Option<u32>> {
            self.join(frames, wins);
            self.wait();
            self.join(frames, wins)
        }

        fn seen<'a>(&'a self, frames: &'a [(usize, u32, &str, Rect, bool)]) -> Vec<Seen<'a>> {
            frames
                .iter()
                .map(|(n, pid, title, rect, shows)| Seen {
                    handle: &self.handles[*n],
                    pid: *pid,
                    title,
                    rect: *rect,
                    shows: *shows,
                    minimized: self.minimized.contains(n),
                    active: self.active.contains(n),
                    old: self.old,
                })
                .collect()
        }

        fn all(&mut self, frames: &[(usize, u32, &str, Rect, bool)], wins: &[XWin]) -> Vec<Pair> {
            let mut pairs = std::mem::take(&mut self.pairs);
            let joined = pairs.join(&self.seen(frames), wins, self.in_front);
            self.pairs = pairs;
            joined
        }
    }

    const LEFT_HALF: Rect = Rect {
        x: 40,
        y: 60,
        w: 400,
        h: 300,
    };
    const RIGHT_HALF: Rect = Rect {
        x: 640,
        y: 60,
        w: 400,
        h: 300,
    };
    const NOWHERE: Rect = Rect {
        x: 0,
        y: 0,
        w: 0,
        h: 0,
    };

    /// An app that hangs says for good that it is in front, and keys for the
    /// window in front would go to whatever is there by now.
    #[test]
    fn a_window_is_not_in_front_by_its_own_word_while_another_one_is() {
        let wins = [
            xwin(12, 600, "Terminal", LEFT_HALF),
            xwin(10, 500, "Inbox", LEFT_HALF),
            xwin(11, 500, "Compose", RIGHT_HALF),
        ];
        let frames = [
            (0, 500, "Inbox", LEFT_HALF, true),
            (1, 500, "Compose", RIGHT_HALF, true),
            // One that has no X window: only its own word is there.
            (2, 700, "Panel", RIGHT_HALF, true),
        ];
        let mut side = Side::new();
        side.active = &[0];
        for (in_front, focus) in [
            // The window manager names the window of a frame.
            (10, [true, false, false]),
            (11, [false, true, false]),
            // One that is no frame's, and none at all.
            (12, [false, false, false]),
            (99, [false, false, false]),
            (0, [true, false, false]),
        ] {
            side.in_front = in_front;
            assert_eq!(side.focus(&frames, &wins), focus, "{in_front}");
        }
        side.active = &[2];
        side.in_front = 12;
        assert_eq!(side.focus(&frames, &wins), [false, false, true]);
        side.in_front = 10;
        assert_eq!(side.focus(&frames, &wins), [true, false, false]);
        // The X server knows the program of the window in front, and it is
        // not that of the frame.
        side.in_front = 12;
        let mut known = wins.clone();
        known[0].at_home = true;
        assert_eq!(side.focus(&frames, &known), [false; 3]);
        // So does AT-SPI, where that program is on its bus.
        let mut more = frames.to_vec();
        more.push((3, 600, "", NOWHERE, false));
        assert_eq!(side.focus(&more, &wins), [false; 4]);
        // Its app stopped answering, so what it said is of no use any more.
        // One with the active window is in front all the same.
        side.old = true;
        for (in_front, focus) in [
            (12, [false; 3]),
            (0, [false; 3]),
            (10, [true, false, false]),
        ] {
            side.in_front = in_front;
            assert_eq!(side.focus(&frames, &wins), focus, "{in_front}");
        }
    }

    #[test]
    fn frames_meet_their_x_windows_by_process_title_and_place() {
        let wins = [
            xwin(10, 500, "Inbox", LEFT_HALF),
            xwin(11, 500, "Compose", RIGHT_HALF),
            xwin(12, 600, "Terminal", LEFT_HALF),
            xwin(13, 700, "Page - Browser", RIGHT_HALF),
        ];
        // The first two by their title alone, the third with the frame the
        // window manager puts around it, the last by its place alone.
        let frames = [
            (0, 500, "Compose", NOWHERE, true),
            (1, 500, "Inbox", NOWHERE, true),
            (2, 600, "", wins[2].frame, true),
            (3, 700, "Other", RIGHT_HALF, true),
            (4, 800, "Alone", LEFT_HALF, true),
        ];
        assert_eq!(
            Side::new().join(&frames, &wins),
            [Some(11), Some(10), Some(12), Some(13), None]
        );
        // The app's name added to the title, and no place to go by.
        let named = [(0, 700, "Page", Rect::new(0, 0, 9, 9), true)];
        assert_eq!(Side::new().join(&named, &wins), [Some(13)]);
    }

    /// An app that does not know where its window is says 0,0.
    #[test]
    fn a_place_at_0_0_does_not_tell_which_window_it_is() {
        let corner = Rect::new(0, 0, 400, 300);
        let wins = [
            xwin(10, 500, "First", corner),
            xwin(11, 500, "Second", LEFT_HALF),
        ];
        let second = [(0, 500, "Second", corner, true)];
        assert_eq!(Side::new().join(&second, &wins), [Some(11)]);
    }

    #[test]
    fn windows_with_one_title_are_told_apart_by_their_place() {
        let wins = [
            xwin(10, 500, "user@host: ~", RIGHT_HALF),
            xwin(11, 500, "user@host: ~", LEFT_HALF),
        ];
        let frames = [
            (0, 500, "user@host: ~", LEFT_HALF, true),
            (1, 500, "user@host: ~", RIGHT_HALF, true),
        ];
        let told = [Some(11), Some(10)];
        assert_eq!(Side::new().join(&frames, &wins), told);
        // Their order on the screen has no part in it.
        let turned = [wins[1].clone(), wins[0].clone()];
        assert_eq!(Side::new().join(&frames, &turned), told);
    }

    #[test]
    fn windows_that_cannot_be_told_apart_have_no_x_window() {
        let twins = [
            xwin(10, 500, "Doc", LEFT_HALF),
            xwin(11, 600, "Mail", RIGHT_HALF),
            xwin(12, 500, "Doc", LEFT_HALF),
            xwin(13, 700, "Clock", LEFT_HALF),
        ];
        let frames = [
            (0, 500, "Doc", LEFT_HALF, true),
            (1, 500, "Doc", LEFT_HALF, true),
            (2, 600, "Mail", RIGHT_HALF, true),
        ];
        assert_eq!(Side::new().join(&frames, &twins), [None, None, Some(11)]);
        // Two frames and one window that either of them could be.
        let one = &twins[..1];
        assert_eq!(Side::new().join(&frames[..2], one), [None, None]);
        // Two frames whose titles and places fit nothing.
        let wins = [
            xwin(10, 500, "a", LEFT_HALF),
            xwin(11, 500, "b", RIGHT_HALF),
        ];
        let strange = [(0, 500, "x", NOWHERE, true), (1, 500, "y", NOWHERE, true)];
        assert_eq!(Side::new().join(&strange, &wins), [None, None]);
    }

    #[test]
    fn the_one_that_says_it_has_the_focus_is_the_active_window() {
        let wins = [
            xwin(10, 500, "Doc", LEFT_HALF),
            xwin(11, 600, "Mail", RIGHT_HALF),
            xwin(12, 500, "Doc", LEFT_HALF),
            xwin(13, 700, "Clock", LEFT_HALF),
            xwin(14, 500, "Notes", RIGHT_HALF),
        ];
        let frames = [
            (0, 500, "Doc", LEFT_HALF, true),
            (1, 500, "Doc", LEFT_HALF, true),
            (2, 600, "Mail", RIGHT_HALF, true),
            (3, 500, "Notes", RIGHT_HALF, true),
        ];
        let pairs = |active, in_front| {
            let mut side = Side::new();
            (side.active, side.in_front) = (active, in_front);
            side.all(&frames, &wins)
        };
        let [first, other] = [0, 2].map(Pair::WhileActive);
        let guess = Pair::Guess;
        let [mail, notes] = [1, 4].map(Pair::Sure);
        assert_eq!(pairs(&[0], 10), [first, guess(2), mail, notes]);
        assert_eq!(pairs(&[1], 10), [guess(2), first, mail, notes]);
        assert_eq!(pairs(&[0], 12), [other, guess(0), mail, notes]);
        // None of them or both say so, or one that is told to be another
        // window; or the active window is told to be another frame, is
        // another program's, or is not in the list.
        for (active, in_front) in [
            (&[][..], 10),
            (&[0, 1], 10),
            (&[3], 10),
            (&[0], 14),
            (&[0], 11),
            (&[0], 13),
            (&[0], 99),
            (&[0], 0),
        ] {
            let told = pairs(active, in_front);
            assert_eq!(told, [guess(0), guess(2), mail, notes]);
        }
        // Nor by what one said before its app stopped answering.
        let mut side = Side::new();
        side.all(&frames, &wins);
        (side.active, side.in_front, side.old) = (&[0], 10, true);
        let told = side.all(&frames, &wins);
        assert_eq!(told, [guess(0), guess(2), mail, notes]);
    }

    /// With what they say of themselves the list would show the program at
    /// the corner of the screen, where another one can be.
    #[test]
    fn a_window_that_cannot_be_told_has_the_place_of_one_it_could_be() {
        let guess = Pair::Guess;
        let wins = [
            xwin(13, 700, "Clock", LEFT_HALF),
            xwin(10, 500, "Doc", RIGHT_HALF),
            xwin(11, 500, "Doc", LEFT_HALF),
        ];
        let corner = Rect::new(0, 0, 400, 300);
        // A program can count in other units than the X server.
        let half = Rect::new(20, 30, 200, 150);
        for told in [corner, half, NOWHERE] {
            let doc = |n: usize| (n, 500, "Doc", told, true);
            // The third says that it shows, and its window is not listed.
            let pairs = Side::new().all(&[doc(0), doc(1), doc(2)], &wins);
            assert_eq!(pairs, [guess(1), guess(2), Pair::NoWindow]);
        }
        // Where it says it is comes first, then the title, then what is left
        // of its process.
        let wins = [
            xwin(10, 500, "Other", RIGHT_HALF),
            xwin(11, 500, "Doc - App", RIGHT_HALF),
            xwin(12, 500, "Doc - App", LEFT_HALF),
            xwin(13, 500, "Doc - App", LEFT_HALF),
        ];
        let at = |n: usize, title: &'static str, rect: Rect| (n, 500, title, rect, true);
        let two = |a, b| Side::new().all(&[a, b], &wins);
        let placed = |n| at(n, "Doc", LEFT_HALF);
        assert_eq!(two(placed(0), placed(1)), [guess(2), guess(3)]);
        let named = |n| at(n, "Doc", corner);
        assert_eq!(two(named(0), named(1)), [guess(1), guess(2)]);
        let strange = |n| at(n, "Strange", corner);
        assert_eq!(two(strange(0), strange(1)), [guess(0), guess(1)]);
        // An open menu has no title and says where it is. That is no window
        // in the window manager's list.
        let menu = |n| at(n, "", half);
        assert_eq!(two(menu(0), menu(1)), [Pair::NoWindow; 2]);
        let nameless = |n| at(n, "", corner);
        assert_eq!(two(nameless(0), nameless(1)), [guess(0), guess(1)]);
        // What does not show has no place.
        let hidden = |n| (n, 500, "Doc", corner, false);
        assert_eq!(two(hidden(0), hidden(1)), [Pair::NoWindow; 2]);
    }

    #[test]
    fn windows_that_cannot_be_told_apart_do_not_trade_places() {
        let corner = Rect::new(0, 0, 400, 300);
        let frames = [(0, 500, "Doc", corner, true), (1, 500, "Doc", corner, true)];
        let left = xwin(10, 500, "Doc", LEFT_HALF);
        let right = xwin(11, 500, "Doc", RIGHT_HALF);
        let mut side = Side::new();
        let mut xids = |active, in_front, wins: &[XWin]| {
            (side.active, side.in_front) = (active, in_front);
            let pairs = side.all(&frames, wins);
            let xids = pairs.iter().map(|pair| wins[pair.window().unwrap()].xid);
            xids.collect::<Vec<u32>>()
        };
        let (one, other) = ([left.clone(), right.clone()], [right, left]);
        assert_eq!(xids(&[], 0, &one), [10, 11]);
        // The second one is in front now, then another program is.
        assert_eq!(xids(&[1], 10, &one), [11, 10]);
        assert_eq!(xids(&[], 0, &one), [11, 10]);
        assert_eq!(xids(&[], 0, &other), [11, 10]);
        // The number of a window that is gone is another program's now.
        let mut gone = other;
        gone[0].pid = 900;
        let pairs = side.all(&frames, &gone);
        assert_eq!(pairs, [Pair::NoWindow, Pair::Guess(1)]);
    }

    #[test]
    fn a_minimized_window_is_told_from_one_like_it() {
        let mut side = Side::new();
        side.minimized = &[1];
        let [first, second] = [10, 11].map(|xid| xwin(xid, 500, "Doc", LEFT_HALF));
        let frames = [
            (0, 500, "Doc", LEFT_HALF, true),
            (1, 500, "Doc", LEFT_HALF, true),
        ];
        let told = [Some(11), Some(10)];
        assert_eq!(
            side.settle(&frames, &[minimized(first.clone()), second.clone()]),
            told
        );
        // From then on it is known, also where it cannot be told by the others.
        side.minimized = &[];
        assert_eq!(side.join(&frames, &[first.clone(), second.clone()]), told);
        let three = [frames[0], frames[1], (2, 500, "Doc", LEFT_HALF, true)];
        let third = xwin(12, 500, "Doc", LEFT_HALF);
        let mut side = Side::new();
        side.minimized = &[1];
        let wins = [minimized(first.clone()), second.clone(), third.clone()];
        assert_eq!(side.settle(&three, &wins), [None, Some(10), None]);
        side.minimized = &[];
        let wins = [first.clone(), second.clone(), third];
        assert_eq!(side.join(&three, &wins), [None, Some(10), None]);
        // The window manager says it of none, or of both.
        side = Side::new();
        side.minimized = &[1];
        assert_eq!(
            side.join(&frames, &[first.clone(), second.clone()]),
            [None; 2]
        );
        let both = [first, second].map(minimized);
        assert_eq!(side.join(&frames, &both), [None; 2]);
        // One with another title is another window.
        let other = [(1, 500, "Letter", NOWHERE, true)];
        assert_eq!(side.join(&other, &both[..1]), [None]);
    }

    #[test]
    fn a_pair_is_kept_while_its_x_window_is_there() {
        let mut side = Side::new();
        let apart = [
            xwin(10, 500, "Doc", LEFT_HALF),
            xwin(11, 500, "Doc", RIGHT_HALF),
        ];
        let both = |a: Rect, b: Rect| [(0, 500, "Doc", a, true), (1, 500, "Doc", b, true)];
        let pairs = [Some(10), Some(11)];
        assert_eq!(side.settle(&both(LEFT_HALF, RIGHT_HALF), &apart), pairs);
        // Both fill the screen now, in the other order.
        let full = Rect::new(0, 20, 1920, 1060);
        let same = [xwin(11, 500, "Doc", full), xwin(10, 500, "Doc", full)];
        assert_eq!(side.join(&both(full, full), &same), pairs);
        // One list of the window manager came back empty.
        assert_eq!(side.join(&both(full, full), &[]), [None, None]);
        assert_eq!(side.join(&both(full, full), &same), pairs);
        // The window is gone and its number is another program's.
        let other = [xwin(10, 900, "Doc", full), xwin(11, 500, "Doc", full)];
        assert_eq!(side.join(&both(full, full), &other), [None, Some(11)]);
        // A frame that is no longer listed is forgotten.
        assert_eq!(side.join(&both(full, full)[1..], &same), [Some(11)]);
        assert_eq!(side.pairs.kept.len(), 1);
    }

    #[test]
    fn a_minimized_window_without_a_name_keeps_its_x_window() {
        // Two windows of a Qt program and a dialog that was closed before.
        let mut side = Side::new();
        let first = xwin(10, 500, "First", LEFT_HALF);
        let second = xwin(11, 500, "Second", RIGHT_HALF);
        let dialog = (2, 500, "Preferences", LEFT_HALF, false);
        let frames = [
            (0, 500, "First", LEFT_HALF, true),
            (1, 500, "Second", RIGHT_HALF, true),
            dialog,
        ];
        let wins = [first.clone(), second.clone()];
        let pairs = [Some(10), Some(11), None];
        assert_eq!(side.join(&frames, &wins), pairs);
        let hidden = [minimized(first), minimized(second.clone())];
        let frames = [
            (0, 500, "", LEFT_HALF, false),
            (1, 500, "", RIGHT_HALF, false),
            dialog,
        ];
        assert_eq!(side.join(&frames, &hidden), pairs);
        // Seen for the first time like this, the two cannot be told apart.
        assert_eq!(Side::new().join(&frames, &hidden), [None, None, None]);
        // One alone can, and that is not kept.
        let mut side = Side::new();
        let alone = [minimized(second)];
        assert_eq!(side.join(&frames[1..], &alone), [Some(11), None]);
        assert!(side.pairs.kept.is_empty());
    }

    /// The two lists are read one after the other, and a program made with Qt
    /// keeps the object of a window that it closed.
    #[test]
    fn a_window_that_took_the_place_of_another_is_told_by_its_own_object() {
        let main = [xwin(11, 500, "Main", LEFT_HALF)];
        let hidden = main.clone().map(minimized);
        let own = |n, title, shows| (n, 500, title, LEFT_HALF, shows);
        for (old, title) in [("Login", "Main"), ("Main", "Main"), ("Login", "Login")] {
            let mut side = Side::new();
            // It was seen just before it closed, and the other just after.
            let first = [xwin(11, 500, title, LEFT_HALF)];
            assert_eq!(side.settle(&[own(0, old, true)], &first), [Some(11)]);
            let frames = [own(0, old, false), own(1, "Main", true)];
            for _ in 0..2 {
                assert_eq!(side.join(&frames, &main), [None, Some(11)]);
            }
            let frames = [own(0, "", false), own(1, "", false)];
            assert_eq!(side.join(&frames, &hidden), [None, Some(11)]);
        }
        // The old one is not closed, it was moved away meanwhile.
        let mut side = Side::new();
        let wins = [xwin(10, 500, "Login", RIGHT_HALF), main[0].clone()];
        assert_eq!(side.join(&[own(0, "Login", true)], &wins), [Some(11)]);
        let frames = [(0, 500, "Login", RIGHT_HALF, true), own(1, "Main", true)];
        assert_eq!(side.join(&frames, &wins), [Some(10), Some(11)]);
    }

    /// A browser puts what its page does between the two parts of its title,
    /// and tells only AT-SPI so.
    #[test]
    fn a_browser_window_that_plays_sound_is_told_by_its_title() {
        let wins = [
            xwin(11, 500, "Orders - Browser", Rect::new(0, 0, 1600, 900)),
            xwin(12, 500, "Orders 2 - Browser", RIGHT_HALF),
        ];
        // It fills the screen, or it counts in other units than the server.
        for told in [wins[0].rect, Rect::new(50, 30, 800, 450)] {
            let plays = |n| (n, 500, "Orders - Audio playing - Browser", told, true);
            let second = (1, 500, "Orders 2 - Browser", told, true);
            let pairs = Side::new().join(&[plays(0), second], &wins);
            assert_eq!(pairs, [Some(11), Some(12)]);
            assert_eq!(Side::new().join(&[plays(0), plays(1)], &wins), [None; 2]);
        }
        // One part in common is not enough, nor are both in another order.
        for title in [
            "Inbox - Audio playing - Browser",
            "Browser - Audio playing - Orders",
        ] {
            let other = [(0, 500, title, NOWHERE, true)];
            assert_eq!(Side::new().join(&other, &wins[..1]), [None], "{title}");
        }
    }

    #[test]
    fn an_object_of_a_closed_window_gets_no_x_window() {
        // A dialog that a Qt program closed and keeps, and windows of other
        // programs with its title, one of which does not tell its process.
        let wins = [
            xwin(20, 0, "Preferences", LEFT_HALF),
            xwin(21, 900, "Preferences", RIGHT_HALF),
            xwin(10, 500, "Main", RIGHT_HALF),
        ];
        let main = (0, 500, "Main", RIGHT_HALF, true);
        for closed in [LEFT_HALF, NOWHERE] {
            for wins in [&wins[..], &wins[1..], &[wins[0].clone(), wins[2].clone()]] {
                let frames = [main, (1, 500, "Preferences", closed, false)];
                assert_eq!(Side::new().join(&frames, wins), [Some(10), None]);
            }
        }
        // Nor one of its own process that is on the screen.
        let own = [xwin(12, 500, "Preferences", LEFT_HALF)];
        let frames = [(1, 500, "Preferences", LEFT_HALF, false)];
        assert_eq!(Side::new().join(&frames, &own), [None]);
        // It may be a second one of its kind that is minimized: that is for
        // this list only.
        let mut side = Side::new();
        assert_eq!(side.join(&frames, &own.map(minimized)), [Some(12)]);
        assert!(side.pairs.kept.is_empty());
    }

    #[test]
    fn an_app_in_a_sandbox_is_told_by_title_and_size() {
        // AT-SPI knows it by the process of its proxy, which has no window.
        let own = xwin(10, 2, "Doc", LEFT_HALF);
        let frame = (0, 500, "Doc", own.frame, true);
        let joined = |frames: &[(usize, u32, &str, Rect, bool)], wins: &[XWin]| {
            Side::new().join(frames, wins)
        };
        assert_eq!(joined(&[frame], std::slice::from_ref(&own)), [Some(10)]);
        let silent = xwin(10, 0, "Doc", LEFT_HALF);
        assert_eq!(joined(&[frame], std::slice::from_ref(&silent)), [Some(10)]);
        // Another size, another title, or a second window like it that is
        // not told apart by its place.
        let other = xwin(11, 3, "Doc", Rect::new(0, 60, 500, 300));
        assert_eq!(joined(&[frame], &[other]), [None]);
        let other = xwin(11, 3, "Doc 2", LEFT_HALF);
        assert_eq!(joined(&[frame], &[other]), [None]);
        let second = xwin(11, 3, "Doc", RIGHT_HALF);
        let both = [second, own.clone()];
        assert_eq!(joined(&[frame], &both), [Some(10)]);
        let elsewhere = (0, 500, "Doc", Rect::new(0, 0, 400, 300), true);
        assert_eq!(joined(&[elsewhere], &both), [None]);
        let by_size = Side::new().all(&[elsewhere], &both[1..]);
        assert_eq!(by_size, [Pair::Sure(0)]);
        let two = [frame, (1, 500, "Doc", RIGHT_HALF, true)];
        assert_eq!(joined(&two, &both), [Some(10), Some(11)]);
        // A process with a window of its own is in no sandbox, and a window
        // of a process that AT-SPI knows is that one's.
        let main = xwin(12, 500, "Main", RIGHT_HALF);
        assert_eq!(joined(&[frame], &[silent, main]), [None]);
        let neighbour = (1, 2, "Other", RIGHT_HALF, true);
        let both = [frame, neighbour];
        let own = [own];
        assert_eq!(joined(&both, &own), [None, None]);
        assert_eq!(Side::new().all(&both, &own)[0], Pair::NoWindow);
    }

    /// A frame has the focus and the place of the window it is given, and
    /// under an app limit keys and clicks go there. Where another program has
    /// a window with its title, that one could be meant.
    #[test]
    fn an_app_in_a_sandbox_never_gets_a_window_that_could_be_another_ones() {
        // The program counts in other units than the X server.
        let frame = |n: usize| (n, 500, "Doc", Rect::new(20, 30, 200, 150), true);
        let own = xwin(10, 2, "Doc", LEFT_HALF);
        let other = xwin(11, 3, "Doc", RIGHT_HALF);
        let mut side = Side::new();
        side.active = &[0];
        side.in_front = 11;
        let alone = [own.clone()];
        assert_eq!(side.all(&[frame(0)], &alone), [Pair::Guess(0)]);
        // The other one comes to the front, whichever was there before.
        for wins in [[other.clone(), own.clone()], [own.clone(), other.clone()]] {
            assert_eq!(side.all(&[frame(0)], &wins), [Pair::NoWindow]);
        }
        // Nor can two of them be told apart, and `see` would name one of
        // them as the one in front while keys go to the other.
        assert_eq!(side.all(&[frame(0), frame(1)], &alone), [Pair::NoWindow; 2]);
        assert_eq!(side.all(&[frame(0)], &alone), [Pair::Guess(0)]);
        // While it does not answer it keeps the one it had.
        side.old = true;
        assert_eq!(side.all(&[frame(0)], &alone), [Pair::Guess(0)]);
        let anew = [xwin(12, 2, "Doc", LEFT_HALF)];
        assert_eq!(side.all(&[frame(0)], &anew), [Pair::NoWindow]);
    }

    /// A program that closes its window can be busy for a while after that.
    /// It is listed as it was then, and another one can have a window with
    /// the same title and size.
    #[test]
    fn the_window_of_another_app_is_not_taken_for_one_that_closed() {
        let frame = (0, 500, "Doc", LEFT_HALF, true);
        for (own_pid, old) in [(500, false), (500, true), (2, true)] {
            let mut side = Side::new();
            side.active = &[0];
            side.in_front = 11;
            // The place differs in one of the lists only.
            let first = [(0, 500, "Doc", RIGHT_HALF, true)];
            let both = [
                xwin(10, own_pid, "Doc", RIGHT_HALF),
                xwin(11, 900, "Doc", LEFT_HALF),
            ];
            assert_eq!(side.join(&first, &both[..1]), [Some(10)]);
            side.old = old;
            for wins in [&both[1..], &[], &both[1..]] {
                assert_eq!(side.all(&[frame], wins), [Pair::NoWindow], "{own_pid}");
            }
            // It did not close: a list came back without it.
            assert_eq!(side.join(&first, &both), [Some(10)]);
        }
        // One in a sandbox that answers can have made its window anew.
        let mut side = Side::new();
        let own = |xid| [xwin(xid, 2, "Doc", LEFT_HALF)];
        assert_eq!(side.join(&[frame], &own(10)), [Some(10)]);
        assert_eq!(side.join(&[frame], &own(12)), [Some(12)]);
    }

    /// Such as when all windows of a program are maximized, and one of them
    /// opens while the two lists are read.
    #[test]
    fn a_pair_made_by_the_place_against_the_titles_is_not_kept() {
        let frame = |n: usize, title: &'static str| (n, 500, title, LEFT_HALF, true);
        let own = |xid: u32, title: &str| xwin(xid, 500, title, LEFT_HALF);
        let mut side = Side::new();
        side.settle(&[frame(0, "Doc")], &[own(10, "Letter")]);
        let frames = [frame(0, "Doc"), frame(1, "Letter")];
        let wins = [own(10, "Letter"), own(11, "Doc")];
        assert_eq!(side.join(&frames, &wins), [Some(11), Some(10)]);
    }

    /// Its title can change while the two lists are read, to that of a
    /// second window at the same place.
    #[test]
    fn a_pair_is_kept_while_the_frame_is_where_its_window_is() {
        let wins = [
            xwin(10, 500, "Doc", LEFT_HALF),
            xwin(11, 500, "Letter", LEFT_HALF),
        ];
        let mut side = Side::new();
        let frame = |title: &'static str| [(0, 500, title, LEFT_HALF, true)];
        assert_eq!(side.settle(&frame("Doc"), &wins), [Some(10)]);
        assert_eq!(side.join(&frame("Letter"), &wins), [Some(10)]);
        // It goes on like that: then it is the other one's.
        side.wait();
        assert_eq!(side.join(&frame("Letter"), &wins), [Some(11)]);
    }

    /// The two lists are read one after the other. With a tiling window
    /// manager one key makes two windows trade places.
    #[test]
    fn windows_that_traded_places_within_the_first_list_are_told_right_in_the_next() {
        let at = |a: Rect, b: Rect| [(0, 500, "Doc", a, true), (1, 500, "Doc", b, true)];
        let (before, after) = (at(LEFT_HALF, RIGHT_HALF), at(RIGHT_HALF, LEFT_HALF));
        let right = [Some(10), Some(11)];
        // The windows of one program, and of two in a sandbox.
        for (a_pid, b_pid) in [(500, 500), (2, 3)] {
            let wins = |a: Rect, b: Rect| [xwin(10, a_pid, "Doc", a), xwin(11, b_pid, "Doc", b)];
            let (first, then) = (wins(LEFT_HALF, RIGHT_HALF), wins(RIGHT_HALF, LEFT_HALF));
            let mut side = Side::new();
            // The app learns of it a little later than the X server.
            for _ in 0..2 {
                assert_eq!(side.join(&before, &then), [Some(11), Some(10)]);
            }
            // One of the two lists is wrong, and the next one says which.
            assert_eq!(side.join(&after, &then), [None, None]);
            for _ in 0..2 {
                assert_eq!(side.join(&after, &then), right);
            }
            // Once a later list agreed, one that is mixed changes nothing.
            side.wait();
            assert_eq!(side.join(&after, &then), right);
            assert_eq!(side.join(&after, &first), right);
            assert_eq!(side.join(&before, &first), right);
            // Nor does what an app said before it stopped answering, and a
            // pair told by that is not kept.
            let mut side = Side::new();
            assert_eq!(side.settle(&before, &first), right);
            side.old = true;
            for _ in 0..3 {
                assert_eq!(side.join(&before, &then), right);
                side.wait();
            }
            side.old = false;
            assert_eq!(side.join(&before, &then), right);
            side.old = true;
            side.pairs = Pairs::default();
            side.all(&before, &then);
            assert!(side.pairs.kept.is_empty());
        }
        // Nor does a place that no other window has, or that of a window with
        // another title.
        let first = [
            xwin(10, 500, "Doc", LEFT_HALF),
            xwin(11, 500, "Doc", RIGHT_HALF),
        ];
        let away = Rect::new(300, 400, 400, 300);
        let letter = xwin(12, 500, "Letter", away);
        let mut side = Side::new();
        assert_eq!(side.settle(&before, &first), right);
        let [a, b] = first;
        let three = [a, b, letter];
        for wins in [&three[..2], &three, &three, &three] {
            assert_eq!(side.join(&at(away, RIGHT_HALF), wins), right);
            side.wait();
        }
    }

    #[test]
    fn a_popup_does_not_get_the_window_that_is_left() {
        // An open menu is a frame of its own, without a title.
        let wins = [xwin(10, 500, "Doc", LEFT_HALF)];
        let menu = (1, 500, "", Rect::new(60, 90, 120, 200), true);
        assert_eq!(Side::new().join(&[menu], &wins), [None]);
        let frames = [menu, (0, 500, "Doc", LEFT_HALF, true)];
        assert_eq!(Side::new().join(&frames, &wins), [None, Some(10)]);
    }

    /// An app made with Qt that is in a sandbox adds its name to the title
    /// the window manager gets, and another program has a window with the
    /// title alone.
    #[test]
    fn an_app_in_a_sandbox_gets_no_window_while_another_one_could_be_it() {
        let own = xwin(10, 2, "Doc - Notes", LEFT_HALF);
        let larger = Rect::new(640, 60, 500, 350);
        for rect in [LEFT_HALF, RIGHT_HALF, larger] {
            let mut side = Side::new();
            side.in_front = 11;
            let frames = [(0, 500, "Doc", LEFT_HALF, true)];
            let wins = [xwin(11, 900, "Doc", rect), own.clone()];
            assert_eq!(side.all(&frames, &wins), [Pair::NoWindow]);
            assert_eq!(side.focus(&frames, &wins), [false]);
        }
    }

    /// An app that does not know where its window is says 0,0.
    #[test]
    fn a_place_that_nobody_tells_is_a_guess() {
        let told = |frame: (usize, u32, &str, Rect, bool), wins: &[XWin]| {
            let mut side = Side::new();
            let pair = side.all(&[frame], wins)[0];
            let guess = pair.place_is_a_guess(&side.seen(&[frame])[0], wins);
            (pair, guess)
        };
        // Two windows that could be the one of this app in a sandbox.
        let size = Rect::new(0, 0, 400, 300);
        let wins = [
            xwin(10, 2, "Doc", LEFT_HALF),
            xwin(11, 900, "Doc", RIGHT_HALF),
        ];
        let none = Pair::NoWindow;
        assert_eq!(told((0, 500, "Doc", size, true), &wins), (none, true));
        assert_eq!(told((0, 500, "Doc", NOWHERE, true), &wins), (none, true));
        // One that has nothing but the title.
        let other = Rect::new(0, 0, 9, 9);
        let guess = Pair::Guess(0);
        assert_eq!(
            told((0, 500, "Doc", other, true), &wins[..1]),
            (guess, true)
        );
        // A popup is in no list, and its app says where it is.
        let popup = Rect::new(50, 80, 90, 40);
        assert_eq!(told((0, 2, "", popup, true), &wins[..1]), (none, false));
        // One that is told for sure is where its X window is.
        let sure = Pair::Sure(0);
        assert_eq!(told((0, 2, "Doc", size, true), &wins), (sure, false));
        // Without a window manager a window opens at 0,0.
        assert_eq!(told((0, 2, "Doc", size, true), &[]), (none, false));
    }

    #[test]
    fn a_click_in_a_window_that_is_guessed_counts_for_its_own_program_only() {
        let size = Rect::new(0, 0, 400, 300);
        let clicks = |pid: u32, wins: &[XWin]| {
            let frames = [(0, pid, "Doc", size, true), (1, pid, "Doc", size, true)];
            let mut side = Side::new();
            let pairs = side.all(&frames, wins);
            let seen = side.seen(&frames);
            let clicks = pairs.iter().zip(&seen);
            let clicks = clicks.map(|(pair, frame)| pair.for_clicks(frame, wins));
            (pairs.clone(), clicks.collect::<Vec<_>>())
        };
        let twins = |pid: u32| {
            [
                xwin(10, pid, "Doc", LEFT_HALF),
                xwin(11, pid, "Doc", RIGHT_HALF),
            ]
        };
        let guessed = vec![Pair::Guess(0), Pair::Guess(1)];
        let own = clicks(500, &twins(500));
        assert_eq!(own, (guessed, vec![Some(0), Some(1)]));
        // By the title alone, where neither side tells its process.
        let mut side = Side::new();
        let frame = (0, 0, "Doc", Rect::new(0, 0, 9, 9), true);
        let wins = [xwin(10, 0, "Doc", LEFT_HALF)];
        let pair = side.all(&[frame], &wins)[0];
        assert_eq!(pair, Pair::Guess(0));
        assert_eq!(pair.for_clicks(&side.seen(&[frame])[0], &wins), None);
    }

    /// Each of these has a window with just its title.
    #[test]
    fn apps_in_a_sandbox_with_titles_like_each_other_get_their_windows() {
        let wins = [
            xwin(10, 2, "Settings", LEFT_HALF),
            xwin(11, 2, "Settings - Sound", RIGHT_HALF),
        ];
        for second in [500, 600] {
            let frames = [
                (0, 500, "Settings", LEFT_HALF, true),
                (1, second, "Settings - Sound", RIGHT_HALF, true),
            ];
            assert_eq!(Side::new().join(&frames, &wins), [Some(10), Some(11)]);
        }
    }

    /// The window manager does not list the window of an app that just
    /// started yet. That does not make it one in a sandbox.
    #[test]
    fn a_window_that_is_just_opening_does_not_get_another_programs() {
        let frames = [(0, 500, "Doc", RIGHT_HALF, true)];
        let other = |at_home| XWin {
            at_home,
            ..xwin(11, 900, "Doc", RIGHT_HALF)
        };
        let mut side = Side::new();
        side.in_front = 11;
        assert_eq!(side.all(&frames, &[other(true)]), [Pair::NoWindow]);
        assert_eq!(side.focus(&frames, &[other(true)]), [false]);
        // An X server that does not know the process cannot tell. Then it
        // is right as soon as its own window is listed.
        let mut side = Side::new();
        assert_eq!(side.settle(&frames, &[other(false)]), [Some(11)]);
        let own = xwin(10, 500, "Doc", LEFT_HALF);
        for at_home in [false, true] {
            let wins = [other(at_home), own.clone()];
            assert_eq!(side.join(&frames, &wins), [Some(10)]);
        }
    }

    /// The app closed its window, opened the next one, and is busy since.
    #[test]
    fn a_window_that_closed_does_not_get_the_next_one_of_its_busy_app() {
        let first = [xwin(10, 500, "Project A", LEFT_HALF)];
        let frames = [(0, 500, "Project A", LEFT_HALF, true)];
        for (title, rect) in [
            ("Project B", LEFT_HALF),
            ("Project A", RIGHT_HALF),
            ("Project B", RIGHT_HALF),
        ] {
            let next = [xwin(11, 500, title, rect)];
            let mut side = Side::new();
            assert_eq!(side.join(&frames, &first), [Some(10)]);
            side.old = true;
            assert_eq!(side.join(&frames, &first), [Some(10)]);
            for _ in 0..3 {
                assert_eq!(side.all(&frames, &next), [Pair::NoWindow], "{title}");
            }
            // It answers again: now it is a window that closed or has a new
            // name, and one that is there.
            side.old = false;
            let now = [(1, 500, title, rect, true)];
            assert_eq!(side.join(&now, &next), [Some(11)]);
        }
    }

    /// A wrong pair looks as right as the right one then.
    #[test]
    fn no_pair_is_settled_while_both_windows_lie_at_one_place() {
        let at = |a: Rect, b: Rect| [(0, 500, "Doc", a, true), (1, 501, "Doc", b, true)];
        let full = Rect::new(0, 20, 1920, 1060);
        // The windows of two apps in a sandbox, and of one that has both.
        for (a_pid, b_pid) in [(2, 2), (500, 501)] {
            let wins = |a: Rect, b: Rect| [xwin(10, a_pid, "Doc", a), xwin(11, b_pid, "Doc", b)];
            let mut side = Side::new();
            side.join(&at(LEFT_HALF, RIGHT_HALF), &wins(RIGHT_HALF, LEFT_HALF));
            side.wait();
            side.join(&at(full, full), &wins(full, full));
            let apart = side.join(&at(RIGHT_HALF, LEFT_HALF), &wins(RIGHT_HALF, LEFT_HALF));
            assert_eq!(apart, [Some(10), Some(11)]);
        }
    }

    /// A program made with GTK 4 does not say where its windows are. One is
    /// opened while the first one gets the title of its file.
    #[test]
    fn a_pair_that_only_one_list_told_is_told_anew() {
        let z = Rect::new(0, 0, 400, 300);
        let mut side = Side::new();
        let first = [
            xwin(11, 500, "Untitled", RIGHT_HALF),
            xwin(10, 500, "b.txt", LEFT_HALF),
        ];
        let told = side.join(&[(0, 500, "Untitled", z, true)], &first);
        assert_eq!(told, [Some(11)]);
        let frames = [(0, 500, "b.txt", z, true), (1, 500, "c.txt", z, true)];
        let wins = [xwin(11, 500, "c.txt", RIGHT_HALF), first[1].clone()];
        side.join(&frames, &wins);
        assert_eq!(side.join(&frames, &wins), [Some(10), Some(11)]);
        // With one title for both nobody can tell, until two lists did.
        let one_title = [(0, 500, "b.txt", z, true), (1, 500, "b.txt", z, true)];
        let alike = [xwin(11, 500, "b.txt", RIGHT_HALF), first[1].clone()];
        assert_eq!(side.join(&one_title, &alike), [None, None]);
        assert_eq!(side.settle(&frames, &wins), [Some(10), Some(11)]);
        assert_eq!(side.join(&one_title, &alike), [Some(10), Some(11)]);
        // However many lists there are in that time.
        let mut side = Side::new();
        for _ in 0..3 {
            assert_eq!(side.join(&frames, &wins), [Some(10), Some(11)]);
            side.pass(SETTLES / 2);
        }
        assert_eq!(side.join(&one_title, &alike), [Some(10), Some(11)]);
    }

    /// The window manager does not list its window yet, but one of another
    /// program with the same title and size.
    #[test]
    fn an_app_in_a_sandbox_does_not_keep_a_window_that_was_told_too_early() {
        let full = Rect::new(0, 20, 1920, 1060);
        // It says where it is, or how large it is.
        for told in [full, Rect::new(0, 0, 1920, 1060)] {
            let mut side = Side::new();
            let frame = [(0, 500, "Doc", told, true)];
            let own = xwin(10, 2, "Doc", full);
            let other = xwin(11, 3, "Doc", full);
            assert_eq!(side.join(&frame, std::slice::from_ref(&other)), [Some(11)]);
            let both = [own.clone(), other];
            assert_eq!(side.all(&frame, &both), [Pair::NoWindow]);
            let apart = [own, xwin(11, 3, "Letter", full)];
            assert_eq!(side.join(&frame, &apart), [Some(10)]);
            // Once two lists told it, one that looks the same changes nothing.
            assert_eq!(side.settle(&frame, &apart), [Some(10)]);
            assert_eq!(side.join(&frame, &both), [Some(10)]);
        }
        // Nor does one of a program that is known, wherever it is.
        let own = xwin(10, 2, "Doc", RIGHT_HALF);
        let known = XWin {
            at_home: true,
            ..xwin(12, 900, "Doc", LEFT_HALF)
        };
        let mut side = Side::new();
        side.settle(
            &[(0, 500, "Doc", RIGHT_HALF, true)],
            std::slice::from_ref(&own),
        );
        for _ in 0..3 {
            let moved = [(0, 500, "Doc", LEFT_HALF, true)];
            let wins = [known.clone(), own.clone()];
            assert_eq!(side.join(&moved, &wins), [Some(10)]);
            side.wait();
        }
    }

    #[test]
    fn a_window_whose_program_is_known_by_now_is_no_longer_one_in_a_sandbox() {
        let frame = (0, 500, "Doc", LEFT_HALF, true);
        let its = xwin(11, 900, "Doc", LEFT_HALF);
        let at_home = XWin {
            at_home: true,
            ..its.clone()
        };
        let neighbour = (1, 900, "Mail", RIGHT_HALF, true);
        for (frames, wins) in [
            (vec![frame], [at_home]),
            (vec![frame, neighbour], [its.clone()]),
        ] {
            let mut side = Side::new();
            assert_eq!(
                side.settle(&[frame], std::slice::from_ref(&its)),
                [Some(11)]
            );
            assert_eq!(side.all(&frames, &wins)[0], Pair::NoWindow);
        }
    }

    /// Its window is gone, the app still says that it shows, and the only
    /// one with its title is a minimized one of the same app.
    #[test]
    fn a_window_that_just_closed_does_not_get_a_minimized_one_for_good() {
        let own = |xid| xwin(xid, 500, "Doc", LEFT_HALF);
        let small = [minimized(own(11))];
        let frames = |shows| {
            [
                (0, 500, "Doc", LEFT_HALF, shows),
                (1, 500, "", LEFT_HALF, false),
            ]
        };
        let mut side = Side::new();
        side.join(&frames(true), &small);
        side.wait();
        for _ in 0..2 {
            assert_eq!(side.all(&frames(false), &small)[0], Pair::NoWindow);
        }
        // The same when it was no minimized one yet.
        let mut side = Side::new();
        side.join(&frames(true)[..1], &[own(11)]);
        assert_eq!(side.join(&frames(false), &[own(11)]), [None, None]);
        assert_eq!(side.all(&frames(false), &small)[0], Pair::NoWindow);
    }

    #[test]
    fn a_pair_is_let_go_when_the_lists_speak_against_it_for_a_while() {
        let frame = |title: &'static str| [(0, 500, title, LEFT_HALF, true)];
        let wins = [
            xwin(10, 500, "Doc", LEFT_HALF),
            xwin(11, 500, "Letter", LEFT_HALF),
        ];
        let alike = [wins[0].clone(), xwin(11, 500, "Doc", LEFT_HALF)];
        let mut side = Side::new();
        side.settle(&frame("Doc"), &wins);
        // One that agrees in between ends it.
        for _ in 0..2 {
            assert_eq!(side.join(&frame("Letter"), &wins), [Some(10)]);
            assert_eq!(side.join(&frame("Doc"), &wins), [Some(10)]);
            side.wait();
        }
        // One in which both could be it does not.
        assert_eq!(side.join(&frame("Letter"), &wins), [Some(10)]);
        assert_eq!(side.join(&frame("Doc"), &alike), [Some(10)]);
        side.wait();
        assert_eq!(side.join(&frame("Letter"), &wins), [Some(11)]);
        // And the object of a window that is closed has none.
        let closed = [(0, 500, "Letter", LEFT_HALF, false)];
        side.settle(&frame("Letter"), &wins);
        assert_eq!(side.join(&closed, &wins), [None]);
        side.wait();
        assert_eq!(side.join(&closed, &wins), [None]);
        assert!(side.pairs.kept.is_empty());
    }

    #[test]
    fn a_window_made_anew_is_kept_like_the_one_before() {
        let frame = [(0, 500, "Doc", LEFT_HALF, true)];
        let own = |xid| xwin(xid, 500, "Doc", LEFT_HALF);
        let mut side = Side::new();
        assert_eq!(side.settle(&frame, &[own(10)]), [Some(10)]);
        assert_eq!(side.settle(&frame, &[own(12)]), [Some(12)]);
        assert_eq!(side.join(&frame, &[own(13), own(12)]), [Some(12)]);
    }
}
