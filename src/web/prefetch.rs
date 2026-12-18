//! Puts the pages of open todos on disk ahead of time, a few at once, in web views nobody sees.

use std::{collections::VecDeque, rc::Rc, time::Duration};

use gpui_kit::{
    Context, IntoElement, ParentElement as _, Styled as _, Task, Window, div, px, relative,
};

use super::{Event, Load, Message, Page, Purpose, is_at, reporter};
use crate::{Sumi, View, palette::Palette};

/// Only useful where a page on disk can be shown without asking GitHub first.
pub const SUPPORTED: bool = cfg!(any(target_os = "macos", test));
/// Pages loaded at once. Each takes a process, and GitHub limits how fast pages may be read.
const WORKERS: usize = 4;
const PAGE_TIMEOUT: Duration = Duration::from_secs(20);
/// Pages in a row that GitHub would not show before giving up, as it may be limiting us.
const MAX_MISSES: usize = 3;

struct Worker {
    id: usize,
    page: Rc<dyn Page>,
    number: u64,
    version: Option<String>,
    /// The document has been read, and the rest of the page has loaded.
    ready: bool,
    finished: bool,
    _timeout: Option<Task<()>>,
}

#[derive(Default)]
pub struct Prefetch {
    queue: VecDeque<u64>,
    workers: Vec<Worker>,
    next_id: usize,
    opening: Option<Task<()>>,
    done: usize,
    misses: usize,
    /// Stopped because the web view is not logged in.
    needs_login: bool,
}

impl Prefetch {
    /// Pages done, and pages in all. `None` when there is nothing to do.
    pub fn progress(&self) -> Option<(usize, usize)> {
        let left = self.queue.len() + self.workers.len();
        (left > 0).then_some((self.done, self.done + left))
    }

    pub fn stop(&mut self) {
        *self = Self {
            next_id: self.next_id,
            needs_login: self.needs_login,
            ..Self::default()
        };
    }
}

impl Sumi {
    /// Queues every open todo whose page is not on disk yet, or has changed since.
    pub fn start_prefetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !SUPPORTED || self.preferences.no_prefetch {
            return;
        }
        // What is on screen comes first.
        let mut views = vec![View::Open, View::Inbox];
        views.sort_by_key(|view| *view != self.view);
        let wanted: VecDeque<_> = views
            .into_iter()
            .flat_map(|view| self.all_rows(view))
            .filter_map(|row| row.number)
            .filter(|number| self.needs_prefetch(*number))
            .filter(|number| {
                let mut workers = self.pages.prefetch.workers.iter();
                !workers.any(|worker| worker.number == *number)
            })
            .collect();
        let prefetch = &mut self.pages.prefetch;
        prefetch.queue = wanted;
        prefetch.needs_login = false;
        prefetch.misses = 0;
        if prefetch.queue.is_empty() {
            return;
        }
        let opened = self.opened;
        self.pages.prefetch.opening = Some(cx.spawn_in(window, async move |this, cx| {
            loop {
                let next = this.update(cx, |this, _| {
                    let prefetch = &mut this.pages.prefetch;
                    if prefetch.workers.len() >= WORKERS || prefetch.queue.is_empty() {
                        return None;
                    }
                    prefetch.next_id += 1;
                    Some((prefetch.next_id, this.backend.open_page.clone()))
                });
                let Ok(Some((id, open))) = next else {
                    return;
                };
                let report = reporter(this.clone(), cx, move |this, event, window, cx| {
                    if this.opened == opened {
                        this.prefetch_event(id, event, window, cx);
                    }
                });
                let Ok(page) = open(report, Purpose::Prefetch, cx) else {
                    this.update(cx, |this, _| this.pages.prefetch.stop()).ok();
                    return;
                };
                this.update_in(cx, |this, window, cx| {
                    this.pages.prefetch.workers.push(Worker {
                        id,
                        page,
                        number: 0,
                        version: None,
                        ready: false,
                        finished: false,
                        _timeout: None,
                    });
                    this.prefetch_next(id, window, cx);
                })
                .ok();
            }
        }));
        cx.notify();
    }

    /// Caches every page again, also the ones that have not changed, for when pages on disk
    /// look wrong.
    pub fn refresh_cache(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !SUPPORTED || self.preferences.no_prefetch {
            return;
        }
        self.pages.prefetch.stop();
        self.pages.forget_saved();
        self.start_prefetch(window, cx);
    }

    /// After logging in, what could not be read before can be.
    pub fn resume_prefetch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.prefetch.needs_login {
            self.start_prefetch(window, cx);
        }
    }

    fn needs_prefetch(&self, number: u64) -> bool {
        let version = self.version_of(number);
        version.is_some() && self.pages.saved.get(&number) != version.as_ref()
    }

    fn prefetch_next(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let number = loop {
            match self.pages.prefetch.queue.pop_front() {
                // It may have been opened from the list in the meantime.
                Some(number) if !self.needs_prefetch(number) => self.pages.prefetch.done += 1,
                next => break next,
            }
        };
        let Some(number) = number else {
            let prefetch = &mut self.pages.prefetch;
            prefetch.workers.retain(|worker| worker.id != id);
            if prefetch.workers.is_empty() {
                prefetch.done = 0;
            }
            return;
        };
        let version = self.version_of(number);
        let url = self.page_url(number);
        let timer = cx.background_executor().timer(PAGE_TIMEOUT);
        let timeout = cx.spawn_in(window, async move |this, cx| {
            timer.await;
            this.update_in(cx, |this, window, cx| {
                this.pages.prefetch.done += 1;
                this.prefetch_next(id, window, cx);
            })
            .ok();
        });
        let mut workers = self.pages.prefetch.workers.iter_mut();
        if let Some(worker) = workers.find(|worker| worker.id == id) {
            worker.number = number;
            worker.version = version;
            worker.ready = false;
            worker.finished = false;
            worker._timeout = Some(timeout);
            worker.page.load(&url, Load::Fresh);
        }
    }

    fn prefetch_event(
        &mut self,
        id: usize,
        event: Event,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut workers = self.pages.prefetch.workers.iter();
        let Some(worker) = workers.position(|worker| worker.id == id) else {
            return;
        };
        let worker = &self.pages.prefetch.workers[worker];
        let (number, version) = (worker.number, worker.version.clone());
        let mut finished = worker.finished;
        let mut ready = worker.ready;
        match event {
            Event::Finished => finished = true,
            // Most likely offline. The next reload of the list starts over.
            Event::Failed => {
                self.pages.prefetch.stop();
                return cx.notify();
            }
            Event::Message(text) => {
                let Ok(Message::Ready {
                    url,
                    title,
                    signed_in,
                }) = serde_json::from_str(&text)
                else {
                    return;
                };
                if !is_at(&url, &self.page_url(number)) {
                    return;
                }
                ready = true;
                if title.contains(&format!("#{number}")) {
                    self.pages.prefetch.misses = 0;
                    // The todo may have been changed from the list while its page loaded.
                    if let Some(version) = version
                        && self.version_of(number).as_ref() == Some(&version)
                        && !self.changes.contains_key(&number)
                    {
                        self.remember_page(number, version);
                    }
                } else {
                    self.pages.prefetch.misses += 1;
                    self.pages.prefetch.needs_login = !signed_in;
                    if !signed_in || self.pages.prefetch.misses >= MAX_MISSES {
                        self.pages.prefetch.stop();
                        return cx.notify();
                    }
                }
            }
            Event::Started | Event::NewWindow(_) => return,
        }
        // The two arrive in either order.
        if ready && finished {
            self.pages.prefetch.done += 1;
            return self.prefetch_next(id, window, cx);
        }
        let mut workers = self.pages.prefetch.workers.iter_mut();
        if let Some(worker) = workers.find(|worker| worker.id == id) {
            worker.ready = ready;
            worker.finished = finished;
        }
    }

    /// A thin line along the bottom of the window.
    pub fn render_prefetch(&self, colors: Palette) -> impl IntoElement + use<> {
        let progress = self.pages.prefetch.progress();
        let part = progress.map_or(0., |(done, total)| done as f32 / total as f32);
        // Always there, so that the list does not move when it appears.
        div()
            .h(px(2.))
            .flex_none()
            .w_full()
            .children(progress.map(|_| div().h_full().w(relative(part.max(0.01))).bg(colors.ring)))
    }
}
