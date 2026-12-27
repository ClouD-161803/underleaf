use super::Error;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Condvar, Mutex};
use std::task::{Context, Poll, Waker};

struct State<T> {
    value: Option<Result<T, Error>>,
    waker: Option<Waker>,
    answered: bool,
}

struct Slot<T> {
    state: Mutex<State<T>>,
    ready: Condvar,
}

pub struct Pending<T>(Arc<Slot<T>>);

pub(super) struct Reply<T>(Arc<Slot<T>>);

pub(super) fn pending<T>() -> (Reply<T>, Pending<T>) {
    let slot = Arc::new(Slot {
        state: Mutex::new(State {
            value: None,
            waker: None,
            answered: false,
        }),
        ready: Condvar::new(),
    });
    (Reply(slot.clone()), Pending(slot))
}

impl<T> Reply<T> {
    pub fn cancelled(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }

    pub fn send(&self, value: Result<T, Error>) {
        let waker = {
            let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.answered {
                return;
            }
            state.answered = true;
            state.value = Some(value);
            state.waker.take()
        };
        self.0.ready.notify_all();
        if let Some(waker) = waker {
            waker.wake();
        }
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        self.send(Err(Error::Cancelled));
    }
}

impl<T> Pending<T> {
    pub(super) fn done(value: Result<T, Error>) -> Self {
        let (reply, pending) = pending();
        reply.send(value);
        pending
    }

    pub(super) fn ready(&self, timeout: std::time::Duration) -> bool {
        let state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        let answered = |state: &mut State<T>| !state.answered;
        let waited = self.0.ready.wait_timeout_while(state, timeout, answered);
        waited.unwrap_or_else(|e| e.into_inner()).0.answered
    }

    pub fn wait(self) -> Result<T, Error> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            if let Some(value) = state.value.take() {
                return value;
            }
            if state.answered {
                return Err(Error::Cancelled);
            }
            state = self.0.ready.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }
}

impl<T> Future for Pending<T> {
    type Output = Result<T, Error>;

    fn poll(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        let mut state = self.0.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(value) = state.value.take() {
            return Poll::Ready(value);
        }
        if state.answered {
            return Poll::Ready(Err(Error::Cancelled));
        }
        state.waker = Some(context.waker().clone());
        Poll::Pending
    }
}
