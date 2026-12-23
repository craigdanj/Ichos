//! An app that the window system can call back into while it is already
//! running.
//!
//! Drawing or handling an event can itself make the system send the window
//! more events before returning: opening a file dialog takes the keyboard
//! focus away, and a blocking one runs a whole event loop. The app can't be
//! borrowed twice, so events that arrive meanwhile wait here and are
//! delivered as soon as it is free.

use baseview::{Event, MouseEvent};
use std::cell::RefCell;
use std::collections::VecDeque;

pub(crate) struct Reentrant<A> {
    app: RefCell<A>,
    waiting: RefCell<VecDeque<Event>>,
}

impl<A> Reentrant<A> {
    pub(crate) fn new(app: A) -> Self {
        Self {
            app: RefCell::new(app),
            waiting: RefCell::new(VecDeque::new()),
        }
    }

    /// Whether the app is running now, further up the stack.
    pub(crate) fn is_busy(&self) -> bool {
        self.app.try_borrow_mut().is_err()
    }

    /// Runs `f` on the app, then `deliver`s the events that arrived while it
    /// ran. `None`, without running `f`, if the app is already running.
    pub(crate) fn run<R>(
        &self,
        f: impl FnOnce(&mut A) -> R,
        deliver: impl Fn(&mut A, &Event),
    ) -> Option<R> {
        let result = f(&mut *self.app.try_borrow_mut().ok()?);
        loop {
            // A statement of its own, so the queue is free during `deliver`.
            let next = self.waiting.borrow_mut().pop_front();
            let Some(event) = next else { break };
            deliver(&mut self.app.borrow_mut(), &event);
        }
        Some(result)
    }

    /// Keeps `event` until the app is free. Of a run of pointer moves only
    /// the last is kept, so a long wait doesn't pile them up.
    pub(crate) fn defer(&self, event: Event) {
        let is_move = |e: &Event| matches!(e, Event::Mouse(MouseEvent::CursorMoved { .. }));
        let mut waiting = self.waiting.borrow_mut();
        if is_move(&event) && waiting.back().is_some_and(is_move) {
            waiting.pop_back();
        }
        waiting.push_back(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use baseview::WindowEvent;

    fn log(seen: &mut Vec<Event>, event: &Event) {
        seen.push(event.clone());
    }

    #[test]
    fn events_during_a_call_arrive_after_it_in_order() {
        let app = Reentrant::new(Vec::new());
        let seen_inside = app.run(
            |seen| {
                // what a file dialog opened from a frame does
                assert!(app.is_busy());
                assert!(app.run(|_| (), log).is_none());
                app.defer(Event::Window(WindowEvent::Unfocused));
                app.defer(Event::Window(WindowEvent::Focused));
                seen.len()
            },
            log,
        );
        assert_eq!(seen_inside, Some(0));
        assert!(!app.is_busy());
        let seen = app.run(|seen| seen.clone(), log).unwrap();
        assert!(matches!(
            seen[..],
            [
                Event::Window(WindowEvent::Unfocused),
                Event::Window(WindowEvent::Focused)
            ]
        ));
    }

    #[test]
    fn an_event_caused_by_a_delivered_one_arrives_too() {
        let app = Reentrant::new(0);
        app.run(
            |_| app.defer(Event::Window(WindowEvent::Unfocused)),
            |count, _| {
                *count += 1;
                if *count == 1 {
                    app.defer(Event::Window(WindowEvent::Focused));
                }
            },
        );
        assert_eq!(app.run(|count| *count, |_, _| ()), Some(2));
    }
}
