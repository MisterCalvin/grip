/*
 * gRIP
 * Copyright (c) 2018 Alik Aslanyan <cplusplus256@gmail.com>
 * Copyright (c) 2026 MrCalvin
 *
 *
 *    This program is free software; you can redistribute it and/or modify it
 *    under the terms of the GNU General Public License as published by the
 *    Free Software Foundation; either version 3 of the License, or (at
 *    your option) any later version.
 *
 *    This program is distributed in the hope that it will be useful, but
 *    WITHOUT ANY WARRANTY; without even the implied warranty of
 *    MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 *    General Public License for more details.
 *
 *    You should have received a copy of the GNU General Public License
 *    along with this program; if not, write to the Free Software Foundation,
 *    Inc., 59 Temple Place, Suite 330, Boston, MA  02111-1307  USA
 *
 *    In addition, as a special exception, the author gives permission to
 *    link the code of this program with the Half-Life Game Engine ("HL
 *    Engine") and Modified Game Libraries ("MODs") developed by Valve,
 *    L.L.C ("Valve").  You must obey the GNU General Public License in all
 *    respects for all of the code used other than the HL Engine and MODs
 *    from Valve.  If you modify this file, you may extend this exception
 *    to your version of the file, but you are not obligated to do so.  If
 *    you do not wish to do so, delete this exception statement from your
 *    version.
 *
 */

//! Module state and the per-frame dispatch of finished requests.
//!
//! Everything a plugin can hold a handle to lives in [`State`], which belongs
//! to the server's main thread (a thread-local). Natives borrow it only for
//! the moment they need it and never while calling back into AMX Mod X:
//! running a plugin's handler, or even logging a native error (which can run
//! the plugin's error filter), may call other gRIP natives.
//!
//! The HTTP [`Engine`] is shared with the runtime's worker threads and sits
//! behind a mutex. It is created once and survives map changes; only
//! `grip_shutdown` (module detach) stops it.

use std::cell::RefCell;
use std::ffi::{CString, c_char, c_void};
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use reqwest::header::HeaderMap;

use crate::config::{Config, QueueConfig};
use crate::handles::HandleTable;
use crate::http::{Body, CancelHandle, Completion, Engine, Outcome};
use crate::json::Node;
use crate::{Cell, NativeResult};

/// Runs a plugin's response handler (the C++ glue executes the forward).
pub type Handler = extern "C" fn(forward: Cell, user_data: Cell);
/// Reports a native error to AMX Mod X for the plugin that called the native.
pub type ErrorLogger = extern "C" fn(amx: *const c_void, message: *const c_char);
/// Prints a line to the server console.
pub type Printer = extern "C" fn(message: *const c_char);

#[derive(Clone, Debug, Default)]
pub struct RequestOptions {
    pub headers: HeaderMap,
    pub timeout: Option<Duration>,
    /// Parse the response body as JSON on a worker thread.
    pub parse_json: bool,
}

pub struct PendingRequest {
    forward: Cell,
    user_data: Cell,
    handler: Handler,
    /// Dropping it cancels the HTTP request. `None` once cancelled or finished.
    cancel: Option<CancelHandle>,
    /// Cancelled by the plugin; the handler still runs, with the Cancelled state.
    cancelled: bool,
}

pub struct State {
    /// Bumped at every map change. Completions from an older generation
    /// belong to plugins that no longer exist and are dropped.
    pub generation: u64,
    /// False between map end (`grip_deinit`) and the next `grip_init`.
    pub active: bool,
    pub queue: QueueConfig,
    pub bodies: HandleTable<Body>,
    pub options: HandleTable<RequestOptions>,
    pub json: HandleTable<Node>,
    requests: HandleTable<PendingRequest>,
    /// The response whose handler is running right now.
    pub current: Option<Rc<Outcome>>,
    last_dispatch: Option<Instant>,
}

#[derive(Clone, Copy)]
struct Hooks {
    logger: ErrorLogger,
    printer: Printer,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}
static ENGINE: Mutex<Option<Engine>> = Mutex::new(None);
static HOOKS: Mutex<Option<Hooks>> = Mutex::new(None);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    // A panic while holding the lock leaves the data consistent enough for us.
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `f` with the state borrowed. Fails instead of panicking when gRIP is
/// not initialized or the state is already borrowed further up the stack.
pub fn with_state<R>(f: impl FnOnce(&mut State) -> NativeResult<R>) -> NativeResult<R> {
    STATE.with(|cell| {
        let mut guard = cell
            .try_borrow_mut()
            .map_err(|_| "gRIP internal error: re-entrant use of the module state".to_owned())?;
        match guard.as_mut() {
            Some(state) if state.active => f(state),
            _ => Err("gRIP is not initialized".to_owned()),
        }
    })
}

pub fn with_engine<R>(f: impl FnOnce(&mut Engine) -> R) -> NativeResult<R> {
    lock(&ENGINE)
        .as_mut()
        .map(f)
        .ok_or_else(|| "gRIP's HTTP engine is not running".to_owned())
}

fn c_string(text: &str) -> CString {
    CString::new(text.replace('\0', "\\0")).expect("NULs were replaced")
}

/// Reports a native error. Must not be called while the state is borrowed.
pub fn log_error(amx: *const c_void, message: &str) {
    let hooks = *lock(&HOOKS);
    if let Some(h) = hooks {
        (h.logger)(amx, c_string(message).as_ptr());
    } else {
        eprintln!("[gRIP] {message}");
    }
}

/// Prints to the server console. Must not be called while the state is borrowed.
pub fn print(message: &str) {
    let hooks = *lock(&HOOKS);
    let line = format!("[gRIP] {message}\n");
    if let Some(h) = hooks {
        (h.printer)(c_string(&line).as_ptr());
    } else {
        eprint!("{line}");
    }
}

/// Loads the config and makes the natives usable. Called at module attach
/// and again at the start of every map; repeated calls while active are
/// no-ops.
pub fn init(logger: ErrorLogger, printer: Printer, config_path: &str) -> bool {
    *lock(&HOOKS) = Some(Hooks { logger, printer });
    if is_active() {
        return true;
    }

    let config = match std::fs::read_to_string(config_path) {
        Ok(text) => {
            let (config, warnings) = Config::parse(&text);
            for w in warnings {
                print(&format!("{config_path}: {w}"));
            }
            config
        }
        Err(e) => {
            print(&format!(
                "Can't read {config_path} ({e}); using default settings"
            ));
            Config::default()
        }
    };

    let engine_ready = {
        let mut engine = lock(&ENGINE);
        match engine.as_mut() {
            Some(e) => e.reconfigure(&config.http),
            None => Engine::new(&config.http).map(|e| *engine = Some(e)),
        }
    };
    if let Err(e) = engine_ready {
        print(&format!(
            "{e}. HTTP requests will not work until this is fixed."
        ));
    }

    STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let state = guard.get_or_insert_with(|| State {
            generation: 0,
            active: false,
            queue: config.queue.clone(),
            bodies: HandleTable::new(),
            options: HandleTable::new(),
            json: HandleTable::new(),
            requests: HandleTable::new(),
            current: None,
            last_dispatch: None,
        });
        state.queue = config.queue;
        state.active = true;
    });
    true
}

pub fn is_active() -> bool {
    STATE.with(|cell| {
        cell.try_borrow()
            .map(|s| s.as_ref().is_some_and(|s| s.active))
            .unwrap_or(true)
    })
}

/// Map end: plugins are about to be freed, and AMX Mod X has already freed
/// their forwards. Cancels everything in flight and drops all handles,
/// without running any handler.
pub fn deinit() {
    // Take the requests out first so their cancel handles drop after the
    // borrow ends (dropping one only signals the runtime, but keep it simple).
    let requests: Vec<PendingRequest> = STATE.with(|cell| {
        let mut guard = cell.borrow_mut();
        let Some(state) = guard.as_mut() else {
            return Vec::new();
        };
        state.active = false;
        state.generation += 1;
        state.current = None;
        state.last_dispatch = None;
        state.bodies.clear();
        state.options.clear();
        state.json.clear();
        state.requests.drain().map(|(_, r)| r).collect()
    });
    drop(requests);
}

/// Module detach: also stops the HTTP runtime.
pub fn shutdown() {
    deinit();
    if let Some(engine) = lock(&ENGINE).take() {
        engine.shutdown();
    }
    STATE.with(|cell| cell.borrow_mut().take());
}

impl State {
    pub fn add_request(&mut self, forward: Cell, user_data: Cell, handler: Handler) -> Cell {
        self.requests.insert(PendingRequest {
            forward,
            user_data,
            handler,
            cancel: None,
            cancelled: false,
        })
    }

    pub fn set_cancel_handle(&mut self, id: Cell, cancel: CancelHandle) {
        if let Some(r) = self.requests.get_mut(id) {
            r.cancel = Some(cancel);
        }
    }

    pub fn remove_request(&mut self, id: Cell) {
        self.requests.remove(id);
    }

    /// True while the request is in flight: not finished, not cancelled.
    pub fn is_request_active(&self, id: Cell) -> bool {
        self.requests.get(id).is_some_and(|r| r.cancel.is_some())
    }

    pub fn cancel_request(&mut self, id: Cell) -> NativeResult<()> {
        match self.requests.get_mut(id) {
            Some(r) if r.cancel.is_some() => {
                r.cancel = None;
                r.cancelled = true;
                Ok(())
            }
            Some(_) => Err(format!(
                "Request {id} has already finished or been cancelled"
            )),
            None => Err(format!("Invalid request handle {id}")),
        }
    }

    /// How many handlers the next dispatch may run, or `None` if it is too
    /// soon after the last one.
    fn dispatch_budget(&mut self, now: Instant) -> Option<usize> {
        if let Some(last) = self.last_dispatch {
            if now.duration_since(last) < self.queue.delay_between_attempts {
                return None;
            }
        }
        self.last_dispatch = Some(now);
        // When a big backlog builds up, drain it faster.
        let multiplier = (self.requests.len() / 500).max(1);
        Some(self.queue.callbacks_per_frame.saturating_mul(multiplier))
    }

    /// Prepares to run the handler for `completion`. Returns what to call, or
    /// `None` if the completion is stale.
    fn begin_dispatch(&mut self, completion: Completion) -> Option<(Handler, Cell, Cell)> {
        if completion.generation != self.generation {
            return None;
        }
        let request = self.requests.get_mut(completion.id)?;
        let outcome = if request.cancelled {
            Outcome::Cancelled
        } else {
            completion.outcome
        };
        request.cancel = None;
        self.current = Some(Rc::new(outcome));
        Some((request.handler, request.forward, request.user_data))
    }

    fn end_dispatch(&mut self, id: Cell) {
        self.current = None;
        self.requests.remove(id);
    }
}

/// Runs the handlers of finished requests. Called every server frame.
pub fn process_frame() {
    let Ok(Some(budget)) = with_state(|s| Ok(s.dispatch_budget(Instant::now()))) else {
        return;
    };
    let mut handled = 0;
    while handled < budget {
        let Ok(Some(completion)) = with_engine(|e| e.try_recv()) else {
            break;
        };
        let id = completion.id;
        let Ok(Some((handler, forward, user_data))) =
            with_state(|s| Ok(s.begin_dispatch(completion)))
        else {
            continue;
        };
        // No borrow is held here: the handler may call any gRIP native.
        handler(forward, user_data);
        let _ = with_state(|s| {
            s.end_dispatch(id);
            Ok(())
        });
        handled += 1;
    }
}
