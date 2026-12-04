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

//! The C functions behind every gRIP native.
//!
//! `src/cpp/main.cpp` unpacks the AMX parameters and calls these; cbindgen
//! writes their prototypes to `src/cpp/ffi.h`. Each function catches panics,
//! so nothing ever unwinds into the engine, and reports problems as native
//! errors through the logger passed to [`grip_init`].
//!
//! Float results are returned as the bit pattern of the `f32` in a cell,
//! which is exactly what `amx_ftoc` produces, so the glue can return them
//! as-is.

use std::ffi::{c_char, c_void};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::time::Duration;

use reqwest::Method;
use reqwest::header::{HeaderName, HeaderValue};

use crate::http::{Body, Form, FormPart, Outcome, RequestSpec};
use crate::json::{self, Node, Value, json_type};
use crate::state::{self, ErrorLogger, Printer, RequestOptions, with_state};
use crate::strings::{read_bytes, read_str, write_str};
use crate::{Cell, NativeResult};

/// The handle plugins pass for "no body" / "default options".
const EMPTY_HANDLE: Cell = -1;

/// Runs a native body, logging its error (after every borrow has ended) and
/// returning `on_error` if it fails or panics.
fn native(amx: *const c_void, on_error: Cell, f: impl FnOnce() -> NativeResult<Cell>) -> Cell {
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v,
        Ok(Err(message)) => {
            state::log_error(amx, &message);
            on_error
        }
        Err(panic) => {
            let detail = panic
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default();
            state::log_error(amx, &format!("gRIP internal error: {detail}"));
            on_error
        }
    }
}

fn float_cell(f: f32) -> Cell {
    f.to_bits() as Cell
}

fn json_node(handle: Cell) -> NativeResult<Node> {
    with_state(|s| {
        s.json
            .get(handle)
            .cloned()
            .ok_or_else(|| format!("Invalid JSON handle {handle}"))
    })
}

fn new_json_handle(node: Node) -> NativeResult<Cell> {
    with_state(|s| Ok(s.json.insert(node)))
}

fn recursion_limit(limit: Cell) -> NativeResult<usize> {
    usize::try_from(limit)
        .ok()
        .filter(|&l| l > 0)
        .ok_or_else(|| format!("Recursion limit {limit} should be at least 1"))
}

fn current_outcome() -> NativeResult<std::rc::Rc<Outcome>> {
    with_state(|s| {
        s.current
            .clone()
            .ok_or_else(|| "There is no response here: call this from a request handler".to_owned())
    })
}

fn response_body() -> NativeResult<Vec<u8>> {
    match &*current_outcome()? {
        Outcome::Response(r) => Ok(r.body.clone()),
        _ => Err(
            "This request failed, so it has no response body; check grip_get_response_state()"
                .to_owned(),
        ),
    }
}

/// Parses JSON into a new handle. A parse error is written to the error
/// buffer (not raised as a native error) and the handle is 0.
unsafe fn parse_into_handle(
    parsed: Result<Node, String>,
    error_buffer: *mut c_char,
    error_buffer_size: Cell,
) -> NativeResult<Cell> {
    match parsed {
        Ok(node) => {
            if !error_buffer.is_null() && error_buffer_size >= 0 {
                unsafe { write_str(error_buffer, error_buffer_size, "")? };
            }
            new_json_handle(node)
        }
        Err(e) => {
            unsafe { write_str(error_buffer, error_buffer_size, &e)? };
            Ok(0)
        }
    }
}

// ---------------------------------------------------------------------------
// Module lifecycle
// ---------------------------------------------------------------------------

/// Loads `grip.ini` and enables the natives. Safe to call repeatedly.
///
/// # Safety
/// `config_path` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_init(
    error_logger: ErrorLogger,
    printer: Printer,
    config_path: *const c_char,
) -> bool {
    catch_unwind(AssertUnwindSafe(|| {
        let path = unsafe { read_str(config_path, "Config path") }.unwrap_or_default();
        state::init(error_logger, printer, &path)
    }))
    .unwrap_or(false)
}

/// Map end: cancels all requests and frees all handles.
#[unsafe(no_mangle)]
pub extern "C" fn grip_deinit() {
    let _ = catch_unwind(state::deinit);
}

/// Module unload: also stops the HTTP runtime threads.
#[unsafe(no_mangle)]
pub extern "C" fn grip_shutdown() {
    let _ = catch_unwind(state::shutdown);
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_is_initialized() -> bool {
    state::is_active()
}

/// Runs handlers of finished requests. Called every frame.
#[unsafe(no_mangle)]
pub extern "C" fn grip_process_request() {
    let _ = catch_unwind(state::process_frame);
}

// ---------------------------------------------------------------------------
// Requests
// ---------------------------------------------------------------------------

/// # Safety
/// `str` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_body_from_string(amx: *const c_void, str: *const c_char) -> Cell {
    native(amx, 0, || {
        let bytes = unsafe { read_bytes(str, "Body string") }?.to_vec();
        with_state(|s| Ok(s.bodies.insert(Body::Bytes(bytes))))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_body_from_json(
    amx: *const c_void,
    value: Cell,
    pretty: bool,
    recursion_limit_: Cell,
) -> Cell {
    native(amx, 0, || {
        let text = json::serialize(
            &json_node(value)?,
            pretty,
            recursion_limit(recursion_limit_)?,
        )?;
        with_state(|s| Ok(s.bodies.insert(Body::Bytes(text.into_bytes()))))
    })
}

/// A body read from a file when the request is sent, streamed rather than
/// loaded into memory. The file must exist now; if it is gone or unreadable
/// by the time the request runs, the request fails with that error.
///
/// # Safety
/// `file` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_body_from_file(amx: *const c_void, file: *const c_char) -> Cell {
    native(amx, 0, || {
        let path = unsafe { read_str(file, "File path") }?;
        let meta = std::fs::metadata(&path).map_err(|e| format!("Can't read {path}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{path} is not a file"));
        }
        with_state(|s| Ok(s.bodies.insert(Body::File(PathBuf::from(path)))))
    })
}

/// An empty form body. URL-encoded unless `multipart`; only a multipart form
/// can hold files.
#[unsafe(no_mangle)]
pub extern "C" fn grip_body_create_form(amx: *const c_void, multipart: bool) -> Cell {
    native(amx, 0, || {
        with_state(|s| {
            Ok(s.bodies.insert(Body::Form(Form {
                multipart,
                parts: Vec::new(),
            })))
        })
    })
}

fn with_form(body: Cell, f: impl FnOnce(&mut Form) -> NativeResult<()>) -> NativeResult<Cell> {
    with_state(|s| match s.bodies.get_mut(body) {
        Some(Body::Form(form)) => f(form).map(|_| 1),
        Some(_) => Err(format!(
            "Body {body} is not a form: create it with grip_body_create_form"
        )),
        None => Err(format!("Invalid body handle {body}")),
    })
}

/// # Safety
/// `name` and `value` must be NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_body_form_add_field(
    amx: *const c_void,
    body: Cell,
    name: *const c_char,
    value: *const c_char,
) -> Cell {
    native(amx, 0, || {
        let name = unsafe { read_str(name, "Field name") }?;
        let value = unsafe { read_str(value, "Field value") }?;
        with_form(body, |form| {
            form.parts.push(FormPart::Field { name, value });
            Ok(())
        })
    })
}

/// Adds a file to a multipart form. It is read when the request is sent.
/// An empty `filename` means the file's own name; an empty `content_type`
/// means `application/octet-stream`.
///
/// # Safety
/// `name`, `file`, `filename` and `content_type` must be NUL-terminated
/// strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_body_form_add_file(
    amx: *const c_void,
    body: Cell,
    name: *const c_char,
    file: *const c_char,
    filename: *const c_char,
    content_type: *const c_char,
) -> Cell {
    native(amx, 0, || {
        let name = unsafe { read_str(name, "Field name") }?;
        let path = PathBuf::from(unsafe { read_str(file, "File path") }?);
        let mut filename = unsafe { read_str(filename, "File name") }?;
        let mut content_type = unsafe { read_str(content_type, "Content type") }?;
        let meta =
            std::fs::metadata(&path).map_err(|e| format!("Can't read {}: {e}", path.display()))?;
        if !meta.is_file() {
            return Err(format!("{} is not a file", path.display()));
        }
        if filename.is_empty() {
            filename = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        if content_type.is_empty() {
            content_type = "application/octet-stream".to_owned();
        }
        // Checked now so the mistake is reported where it was made.
        reqwest::multipart::Part::text("")
            .mime_str(&content_type)
            .map_err(|_| format!("Invalid content type `{content_type}`"))?;
        with_form(body, |form| {
            if !form.multipart {
                return Err(
                    "Files need a multipart form: grip_body_create_form(.multipart = true)"
                        .to_owned(),
                );
            }
            form.parts.push(FormPart::File {
                name,
                path,
                filename,
                content_type,
            });
            Ok(())
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_destroy_body(amx: *const c_void, body: Cell) -> Cell {
    native(amx, 0, || {
        with_state(|s| {
            s.bodies
                .remove(body)
                .map(|_| 1)
                .ok_or_else(|| format!("Invalid body handle {body}"))
        })
    })
}

/// Starts a request. Returns the request handle, or 0 on error (the glue then
/// unregisters the forward).
///
/// # Safety
/// `uri` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_request(
    amx: *const c_void,
    forward: Cell,
    uri: *const c_char,
    body: Cell,
    request_type: Cell,
    handler: Option<extern "C" fn(forward: Cell, user_data: Cell)>,
    options: Cell,
    user_data: Cell,
) -> Cell {
    native(amx, 0, || unsafe {
        start_request(
            forward,
            uri,
            body,
            request_type,
            None,
            handler,
            options,
            user_data,
        )
    })
}

/// Like [`grip_request`], but a successful (2xx) response body is streamed
/// into `file` instead of being kept in memory. The file is written under a
/// temporary name next to it and renamed into place once complete, so it is
/// never left half-written. Other statuses leave the file alone and keep the
/// body in memory, so the handler can read the server's error message.
///
/// # Safety
/// `uri` and `file` must be NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_request_to_file(
    amx: *const c_void,
    forward: Cell,
    uri: *const c_char,
    body: Cell,
    request_type: Cell,
    file: *const c_char,
    handler: Option<extern "C" fn(forward: Cell, user_data: Cell)>,
    options: Cell,
    user_data: Cell,
) -> Cell {
    native(amx, 0, || {
        let path = PathBuf::from(unsafe { read_str(file, "File path") }?);
        if path.as_os_str().is_empty() {
            return Err("File path is empty".to_owned());
        }
        if path.is_dir() {
            return Err(format!("{} is a directory", path.display()));
        }
        let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
        if let Some(dir) = parent {
            if !dir.is_dir() {
                return Err(format!(
                    "Can't save to {}: folder {} does not exist",
                    path.display(),
                    dir.display()
                ));
            }
        }
        unsafe {
            start_request(
                forward,
                uri,
                body,
                request_type,
                Some(path),
                handler,
                options,
                user_data,
            )
        }
    })
}

#[allow(clippy::too_many_arguments)]
unsafe fn start_request(
    forward: Cell,
    uri: *const c_char,
    body: Cell,
    request_type: Cell,
    save_to: Option<PathBuf>,
    handler: Option<extern "C" fn(forward: Cell, user_data: Cell)>,
    options: Cell,
    user_data: Cell,
) -> NativeResult<Cell> {
    let handler = handler.ok_or("Request handler is null")?;
    let method = match request_type {
        0 => Method::GET,
        1 => Method::POST,
        2 => Method::PUT,
        3 => Method::DELETE,
        t => return Err(format!("Invalid request type {t}")),
    };
    let uri = unsafe { read_str(uri, "URI") }?;
    let url = reqwest::Url::parse(&uri).map_err(|e| format!("Invalid URI `{uri}`: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(format!(
            "Unsupported URI scheme in `{uri}`: use http or https"
        ));
    }

    with_state(|s| {
        let body = match body {
            EMPTY_HANDLE => Body::empty(),
            h => s
                .bodies
                .get(h)
                .cloned()
                .ok_or_else(|| format!("Invalid body handle {h}"))?,
        };
        let options = match options {
            EMPTY_HANDLE => RequestOptions::default(),
            h => s
                .options
                .get(h)
                .cloned()
                .ok_or_else(|| format!("Invalid options handle {h}"))?,
        };
        let spec = RequestSpec {
            method,
            url,
            body,
            headers: options.headers,
            timeout: options.timeout,
            save_to,
            parse_json: options.parse_json,
        };
        let id = s.add_request(forward, user_data, handler);
        let generation = s.generation;
        match state::with_engine(|e| e.submit(id, generation, spec)) {
            Ok(cancel) => {
                s.set_cancel_handle(id, cancel);
                Ok(id)
            }
            Err(e) => {
                s.remove_request(id);
                Err(e)
            }
        }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_cancel_request(amx: *const c_void, request: Cell) -> Cell {
    native(amx, 0, || {
        with_state(|s| s.cancel_request(request).map(|_| 1))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_is_request_active(request: Cell) -> Cell {
    with_state(|s| Ok(s.is_request_active(request) as Cell)).unwrap_or(0)
}

/// `GripResponseState` of the current response.
#[unsafe(no_mangle)]
pub extern "C" fn grip_get_response_state(amx: *const c_void) -> Cell {
    native(amx, 0, || {
        Ok(match &*current_outcome()? {
            Outcome::Cancelled => 1,
            Outcome::Error(_) => 2,
            Outcome::Response(_) => 3,
            Outcome::Timeout => 4,
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_get_response_status_code(amx: *const c_void) -> Cell {
    native(amx, -1, || match &*current_outcome()? {
        Outcome::Response(r) => Ok(Cell::from(r.status)),
        _ => Err(
            "This request failed, so it has no HTTP status; check grip_get_response_state()"
                .to_owned(),
        ),
    })
}

/// # Safety
/// `buffer` must hold `size + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_get_error_description(
    amx: *const c_void,
    buffer: *mut c_char,
    size: Cell,
) -> Cell {
    native(amx, 0, || {
        let text = match &*current_outcome()? {
            Outcome::Error(e) => e.clone(),
            Outcome::Cancelled => "Request was cancelled".to_owned(),
            Outcome::Timeout => "Request timed out".to_owned(),
            Outcome::Response(_) => {
                return Err("This request succeeded, so it has no error description".to_owned());
            }
        };
        unsafe { write_str(buffer, size, &text) }
    })
}

/// The body is decoded as UTF-8; invalid bytes become U+FFFD.
///
/// # Safety
/// `buffer` must hold `size + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_get_response_body_string(
    amx: *const c_void,
    buffer: *mut c_char,
    size: Cell,
) -> Cell {
    native(amx, 0, || {
        let body = response_body()?;
        unsafe { write_str(buffer, size, &String::from_utf8_lossy(&body)) }
    })
}

/// # Safety
/// `error_buffer` must hold `error_buffer_size + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_parse_response_body(
    amx: *const c_void,
    error_buffer: *mut c_char,
    error_buffer_size: Cell,
) -> Cell {
    native(amx, 0, || {
        let outcome = current_outcome()?;
        // Parsed on a worker thread (grip_options_parse_json or
        // grip_json_parse_file_async): nothing is left to do here.
        let ready = match &*outcome {
            Outcome::Response(r) => r.parsed.borrow_mut().take(),
            _ => None,
        };
        let parsed = match ready {
            Some(result) => result.map(json::DetachedTree::into_node),
            None => json::parse_slice(&response_body()?).map_err(|e| e.to_string()),
        };
        unsafe { parse_into_handle(parsed, error_buffer, error_buffer_size) }
    })
}

/// `timeout` in seconds; -1 for none.
#[unsafe(no_mangle)]
pub extern "C" fn grip_create_default_options(amx: *const c_void, timeout: f32) -> Cell {
    native(amx, 0, || {
        let timeout = if timeout == -1.0 {
            None
        } else if timeout.is_finite() && timeout >= 0.0 {
            Some(Duration::from_secs_f32(timeout))
        } else {
            return Err(format!(
                "Invalid timeout {timeout}: use -1 for none or a number of seconds"
            ));
        };
        with_state(|s| {
            Ok(s.options.insert(RequestOptions {
                headers: Default::default(),
                timeout,
                parse_json: false,
            }))
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_destroy_options(amx: *const c_void, options: Cell) -> Cell {
    native(amx, 0, || {
        with_state(|s| {
            s.options
                .remove(options)
                .map(|_| 1)
                .ok_or_else(|| format!("Invalid options handle {options}"))
        })
    })
}

/// # Safety
/// `header_name` and `header_value` must be NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_options_add_header(
    amx: *const c_void,
    options: Cell,
    header_name: *const c_char,
    header_value: *const c_char,
) -> Cell {
    native(amx, 0, || {
        let name_bytes = unsafe { read_bytes(header_name, "Header name") }?;
        let value_bytes = unsafe { read_bytes(header_value, "Header value") }?;
        let name = HeaderName::from_bytes(name_bytes).map_err(|_| {
            format!(
                "Invalid header name `{}`",
                String::from_utf8_lossy(name_bytes)
            )
        })?;
        let value = HeaderValue::from_bytes(value_bytes).map_err(|_| {
            format!("Invalid value for header `{name}`: control characters are not allowed")
        })?;
        with_state(|s| {
            let o = s
                .options
                .get_mut(options)
                .ok_or_else(|| format!("Invalid options handle {options}"))?;
            o.headers.insert(name, value);
            Ok(1)
        })
    })
}

/// Parse response bodies of requests using these options as JSON on a worker
/// thread. `grip_json_parse_response_body` in the handler then returns the
/// parsed value without parsing on the server's main thread.
#[unsafe(no_mangle)]
pub extern "C" fn grip_options_parse_json(amx: *const c_void, options: Cell, enable: bool) -> Cell {
    native(amx, 0, || {
        with_state(|s| {
            let o = s
                .options
                .get_mut(options)
                .ok_or_else(|| format!("Invalid options handle {options}"))?;
            o.parse_json = enable;
            Ok(1)
        })
    })
}

// ---------------------------------------------------------------------------
// JSON: parsing, creation, general
// ---------------------------------------------------------------------------

/// # Safety
/// `string` must be a NUL-terminated string; `error_buffer` must hold
/// `error_buffer_size + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_parse_string(
    amx: *const c_void,
    string: *const c_char,
    error_buffer: *mut c_char,
    error_buffer_size: Cell,
) -> Cell {
    native(amx, 0, || {
        let bytes = unsafe { read_bytes(string, "JSON string") }?;
        let parsed = json::parse_slice(bytes).map_err(|e| e.to_string());
        unsafe { parse_into_handle(parsed, error_buffer, error_buffer_size) }
    })
}

/// A file that can't be read is reported in the error buffer, like a parse error.
///
/// # Safety
/// `file` must be a NUL-terminated string; `error_buffer` must hold
/// `error_buffer_size + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_parse_file(
    amx: *const c_void,
    file: *const c_char,
    error_buffer: *mut c_char,
    error_buffer_size: Cell,
) -> Cell {
    native(amx, 0, || {
        let path = unsafe { read_str(file, "File path") }?;
        let parsed = std::fs::read(&path)
            .map_err(|e| format!("Can't read {path}: {e}"))
            .and_then(|bytes| json::parse_slice(&bytes).map_err(|e| e.to_string()));
        unsafe { parse_into_handle(parsed, error_buffer, error_buffer_size) }
    })
}

/// Reads and parses a JSON file on a worker thread, then runs `handler` like
/// a request handler: the state is Successful when the file was read (then
/// `grip_json_parse_response_body` returns the value, or 0 and the parse
/// error) and Error when it could not be read. Returns a handle that works
/// with `grip_cancel_request` and `grip_is_request_active`.
///
/// # Safety
/// `file` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_parse_file_async(
    amx: *const c_void,
    forward: Cell,
    file: *const c_char,
    handler: Option<extern "C" fn(forward: Cell, user_data: Cell)>,
    user_data: Cell,
) -> Cell {
    native(amx, 0, || {
        let handler = handler.ok_or("Handler is null")?;
        let path = PathBuf::from(unsafe { read_str(file, "File path") }?);
        with_state(|s| {
            let id = s.add_request(forward, user_data, handler);
            let generation = s.generation;
            match state::with_engine(|e| e.submit_parse_file(id, generation, path)) {
                Ok(cancel) => {
                    s.set_cancel_handle(id, cancel);
                    Ok(id)
                }
                Err(e) => {
                    s.remove_request(id);
                    Err(e)
                }
            }
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_destroy_json_value(amx: *const c_void, value: Cell) -> Cell {
    native(amx, 0, || {
        with_state(|s| {
            s.json
                .remove(value)
                .map(|_| 1)
                .ok_or_else(|| format!("Invalid JSON handle {value}"))
        })
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_equals(amx: *const c_void, value1: Cell, value2: Cell) -> Cell {
    native(amx, 0, || {
        Ok(json::equals(&json_node(value1)?, &json_node(value2)?) as Cell)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_validate(amx: *const c_void, schema: Cell, value: Cell) -> Cell {
    native(amx, 0, || {
        Ok(json::validate(&json_node(schema)?, &json_node(value)?) as Cell)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_get_type(amx: *const c_void, value: Cell) -> Cell {
    native(amx, 0, || Ok(json_node(value)?.borrow().type_id()))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_init_object(amx: *const c_void) -> Cell {
    native(amx, 0, || {
        new_json_handle(json::node(Value::Object(Default::default())))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_init_array(amx: *const c_void) -> Cell {
    native(amx, 0, || {
        new_json_handle(json::node(Value::Array(Vec::new())))
    })
}

/// # Safety
/// `string` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_init_string(amx: *const c_void, string: *const c_char) -> Cell {
    native(amx, 0, || {
        new_json_handle(json::node(Value::String(unsafe {
            read_str(string, "String")
        }?)))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_init_number(amx: *const c_void, value: Cell) -> Cell {
    native(amx, 0, || new_json_handle(json::from_cell(value)))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_init_float(amx: *const c_void, value: f32) -> Cell {
    native(amx, 0, || new_json_handle(json::from_float(value)))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_init_bool(amx: *const c_void, value: bool) -> Cell {
    native(amx, 0, || new_json_handle(json::node(Value::Bool(value))))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_init_null(amx: *const c_void) -> Cell {
    native(amx, 0, || new_json_handle(json::node(Value::Null)))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_deep_copy(amx: *const c_void, value: Cell) -> Cell {
    native(amx, 0, || {
        new_json_handle(json::deep_copy(&json_node(value)?)?)
    })
}

/// # Safety
/// `buffer` must hold `maxlen + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_get_string(
    amx: *const c_void,
    value: Cell,
    buffer: *mut c_char,
    maxlen: Cell,
) -> Cell {
    native(amx, 0, || {
        let node = json_node(value)?;
        let v = node.borrow();
        unsafe { write_str(buffer, maxlen, v.as_str()?) }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_get_number(amx: *const c_void, value: Cell) -> Cell {
    native(amx, 0, || json_node(value)?.borrow().as_cell())
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_get_float(amx: *const c_void, value: Cell) -> Cell {
    native(amx, 0, || {
        json_node(value)?.borrow().as_float().map(float_cell)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_get_bool(amx: *const c_void, value: Cell) -> Cell {
    native(amx, 0, || {
        json_node(value)?.borrow().as_bool().map(Cell::from)
    })
}

// ---------------------------------------------------------------------------
// JSON arrays
// ---------------------------------------------------------------------------

fn array_element(array: Cell, index: Cell) -> NativeResult<Node> {
    json::array_get(&json_node(array)?, index)
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_get_value(amx: *const c_void, array: Cell, index: Cell) -> Cell {
    native(amx, 0, || new_json_handle(array_element(array, index)?))
}

/// # Safety
/// `buffer` must hold `maxlen + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_array_get_string(
    amx: *const c_void,
    array: Cell,
    index: Cell,
    buffer: *mut c_char,
    maxlen: Cell,
) -> Cell {
    native(amx, 0, || {
        let node = array_element(array, index)?;
        let v = node.borrow();
        unsafe { write_str(buffer, maxlen, v.as_str()?) }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_get_number(amx: *const c_void, array: Cell, index: Cell) -> Cell {
    native(amx, 0, || array_element(array, index)?.borrow().as_cell())
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_get_float(amx: *const c_void, array: Cell, index: Cell) -> Cell {
    native(amx, 0, || {
        array_element(array, index)?
            .borrow()
            .as_float()
            .map(float_cell)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_get_bool(amx: *const c_void, array: Cell, index: Cell) -> Cell {
    native(amx, 0, || {
        array_element(array, index)?
            .borrow()
            .as_bool()
            .map(Cell::from)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_get_count(amx: *const c_void, array: Cell) -> Cell {
    native(amx, 0, || Ok(json::array_len(&json_node(array)?)? as Cell))
}

fn array_replace(array: Cell, index: Cell, value: Node) -> NativeResult<Cell> {
    json::array_replace(&json_node(array)?, index, value).map(|_| 1)
}

fn array_append(array: Cell, value: Node) -> NativeResult<Cell> {
    json::array_append(&json_node(array)?, value).map(|_| 1)
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_replace_value(
    amx: *const c_void,
    array: Cell,
    index: Cell,
    value: Cell,
) -> Cell {
    native(amx, 0, || array_replace(array, index, json_node(value)?))
}

/// # Safety
/// `string` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_array_replace_string(
    amx: *const c_void,
    array: Cell,
    index: Cell,
    string: *const c_char,
) -> Cell {
    native(amx, 0, || {
        array_replace(
            array,
            index,
            json::node(Value::String(unsafe { read_str(string, "String") }?)),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_replace_number(
    amx: *const c_void,
    array: Cell,
    index: Cell,
    value: Cell,
) -> Cell {
    native(amx, 0, || {
        array_replace(array, index, json::from_cell(value))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_replace_float(
    amx: *const c_void,
    array: Cell,
    index: Cell,
    value: f32,
) -> Cell {
    native(amx, 0, || {
        array_replace(array, index, json::from_float(value))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_replace_bool(
    amx: *const c_void,
    array: Cell,
    index: Cell,
    value: bool,
) -> Cell {
    native(amx, 0, || {
        array_replace(array, index, json::node(Value::Bool(value)))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_replace_null(
    amx: *const c_void,
    array: Cell,
    index: Cell,
) -> Cell {
    native(amx, 0, || {
        array_replace(array, index, json::node(Value::Null))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_append_value(
    amx: *const c_void,
    array: Cell,
    value: Cell,
) -> Cell {
    native(amx, 0, || array_append(array, json_node(value)?))
}

/// # Safety
/// `string` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_array_append_string(
    amx: *const c_void,
    array: Cell,
    string: *const c_char,
) -> Cell {
    native(amx, 0, || {
        array_append(
            array,
            json::node(Value::String(unsafe { read_str(string, "String") }?)),
        )
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_append_number(
    amx: *const c_void,
    array: Cell,
    value: Cell,
) -> Cell {
    native(amx, 0, || array_append(array, json::from_cell(value)))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_append_float(
    amx: *const c_void,
    array: Cell,
    value: f32,
) -> Cell {
    native(amx, 0, || array_append(array, json::from_float(value)))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_append_bool(
    amx: *const c_void,
    array: Cell,
    value: bool,
) -> Cell {
    native(amx, 0, || {
        array_append(array, json::node(Value::Bool(value)))
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_append_null(amx: *const c_void, array: Cell) -> Cell {
    native(amx, 0, || array_append(array, json::node(Value::Null)))
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_remove(amx: *const c_void, array: Cell, index: Cell) -> Cell {
    native(amx, 0, || {
        json::array_remove(&json_node(array)?, index).map(|_| 1)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_array_clear(amx: *const c_void, array: Cell) -> Cell {
    native(amx, 0, || match &mut *json_node(array)?.borrow_mut() {
        Value::Array(a) => {
            a.clear();
            Ok(1)
        }
        v => Err(format!("JSON value is {}, not an array", v.type_name())),
    })
}

// ---------------------------------------------------------------------------
// JSON objects
// ---------------------------------------------------------------------------

unsafe fn object_member(object: Cell, name: *const c_char, dot: bool) -> NativeResult<Node> {
    json::get_member(&json_node(object)?, &unsafe { read_str(name, "Key") }?, dot)
}

unsafe fn object_set(
    object: Cell,
    name: *const c_char,
    dot: bool,
    value: Node,
) -> NativeResult<Cell> {
    json::set_member(
        &json_node(object)?,
        &unsafe { read_str(name, "Key") }?,
        dot,
        value,
    )
    .map(|_| 1)
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_get_value(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        new_json_handle(unsafe { object_member(object, name, dot_notation) }?)
    })
}

/// # Safety
/// `name` must be a NUL-terminated string; `buffer` must hold `maxlen + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_get_string(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    buffer: *mut c_char,
    maxlen: Cell,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        let node = unsafe { object_member(object, name, dot_notation) }?;
        let v = node.borrow();
        unsafe { write_str(buffer, maxlen, v.as_str()?) }
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_get_number(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        unsafe { object_member(object, name, dot_notation) }?
            .borrow()
            .as_cell()
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_get_float(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        unsafe { object_member(object, name, dot_notation) }?
            .borrow()
            .as_float()
            .map(float_cell)
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_get_bool(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        unsafe { object_member(object, name, dot_notation) }?
            .borrow()
            .as_bool()
            .map(Cell::from)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_object_get_count(amx: *const c_void, object: Cell) -> Cell {
    native(
        amx,
        0,
        || Ok(json::object_len(&json_node(object)?)? as Cell),
    )
}

/// # Safety
/// `buffer` must hold `maxlen + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_get_name(
    amx: *const c_void,
    object: Cell,
    index: Cell,
    buffer: *mut c_char,
    maxlen: Cell,
) -> Cell {
    native(amx, 0, || {
        let (key, _) = json::object_entry_at(&json_node(object)?, index)?;
        unsafe { write_str(buffer, maxlen, &key) }
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_object_get_value_at(
    amx: *const c_void,
    object: Cell,
    index: Cell,
) -> Cell {
    native(amx, 0, || {
        new_json_handle(json::object_entry_at(&json_node(object)?, index)?.1)
    })
}

/// 1 if the object has a value at `name` (of type `json_type`, unless it is
/// `GripJSONError`), 0 if not. A missing key is not an error.
///
/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_has_value(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    json_type: Cell,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        if !(json_type::NULL..=json_type::ANY).contains(&json_type) {
            return Err(format!("Invalid JSON type {json_type}"));
        }
        let name = unsafe { read_str(name, "Key") }?;
        Ok(
            match json::find_member(&json_node(object)?, &name, dot_notation)? {
                Some(v) => {
                    (json_type == json_type::ANY || v.borrow().type_id() == json_type) as Cell
                }
                None => 0,
            },
        )
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_set_value(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    value: Cell,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || unsafe {
        object_set(object, name, dot_notation, json_node(value)?)
    })
}

/// # Safety
/// `name` and `string` must be NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_set_string(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    string: *const c_char,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        let value = json::node(Value::String(unsafe { read_str(string, "String") }?));
        unsafe { object_set(object, name, dot_notation, value) }
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_set_number(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    number: Cell,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || unsafe {
        object_set(object, name, dot_notation, json::from_cell(number))
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_set_float(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    number: f32,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || unsafe {
        object_set(object, name, dot_notation, json::from_float(number))
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_set_bool(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    value: bool,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || unsafe {
        object_set(object, name, dot_notation, json::node(Value::Bool(value)))
    })
}

/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_set_null(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || unsafe {
        object_set(object, name, dot_notation, json::node(Value::Null))
    })
}

/// 1 if the key was removed, 0 if it was not there.
///
/// # Safety
/// `name` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_object_remove(
    amx: *const c_void,
    object: Cell,
    name: *const c_char,
    dot_notation: bool,
) -> Cell {
    native(amx, 0, || {
        let name = unsafe { read_str(name, "Key") }?;
        json::remove_member(&json_node(object)?, &name, dot_notation).map(Cell::from)
    })
}

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_object_clear(amx: *const c_void, object: Cell) -> Cell {
    native(amx, 0, || match &mut *json_node(object)?.borrow_mut() {
        Value::Object(o) => {
            o.clear();
            Ok(1)
        }
        v => Err(format!("JSON value is {}, not an object", v.type_name())),
    })
}

// ---------------------------------------------------------------------------
// JSON serialization
// ---------------------------------------------------------------------------

#[unsafe(no_mangle)]
pub extern "C" fn grip_json_serial_size(
    amx: *const c_void,
    value: Cell,
    pretty: bool,
    null_byte: bool,
    recursion_limit_: Cell,
) -> Cell {
    native(amx, 0, || {
        let text = json::serialize(
            &json_node(value)?,
            pretty,
            recursion_limit(recursion_limit_)?,
        )?;
        Cell::try_from(text.len() + usize::from(null_byte))
            .map_err(|_| "Serialized JSON is too large".to_owned())
    })
}

/// # Safety
/// `buffer` must hold `maxlen + 1` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_serial_to_string(
    amx: *const c_void,
    value: Cell,
    pretty: bool,
    buffer: *mut c_char,
    maxlen: Cell,
    recursion_limit_: Cell,
) -> Cell {
    native(amx, 0, || {
        let text = json::serialize(
            &json_node(value)?,
            pretty,
            recursion_limit(recursion_limit_)?,
        )?;
        unsafe { write_str(buffer, maxlen, &text) }
    })
}

/// Writes to a temporary file next to the target and renames it into place,
/// so a crash never leaves a half-written file behind.
///
/// # Safety
/// `file` must be a NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn grip_json_serial_to_file(
    amx: *const c_void,
    value: Cell,
    file: *const c_char,
    pretty: bool,
    recursion_limit_: Cell,
) -> Cell {
    native(amx, 0, || {
        let path = unsafe { read_str(file, "File path") }?;
        let text = json::serialize(
            &json_node(value)?,
            pretty,
            recursion_limit(recursion_limit_)?,
        )?;
        let tmp = format!("{path}.grip-tmp");
        std::fs::write(&tmp, text)
            .and_then(|_| std::fs::rename(&tmp, &path))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                format!("Can't write {path}: {e}")
            })?;
        Ok(1)
    })
}
