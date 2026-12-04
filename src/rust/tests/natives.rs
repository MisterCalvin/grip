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

//! Drives the exported natives the way the C++ glue and a plugin would,
//! against a small HTTP server on localhost. Everything runs in one test
//! because the module state is process-wide, like on a real server.

use std::cell::RefCell;
use std::ffi::{CStr, CString, c_char, c_void};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Mutex;
use std::thread;
use std::time::{Duration, Instant};

use grip_rust::Cell;
use grip_rust::ffi::*;

// ---------------------------------------------------------------- server

fn serve(listener: TcpListener) {
    for stream in listener.incoming().flatten() {
        thread::spawn(move || handle(stream));
    }
}

fn handle(mut stream: TcpStream) {
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut request_line = String::new();
    reader.read_line(&mut request_line).unwrap();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let path = parts.next().unwrap_or_default().to_owned();
    let mut headers = Vec::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        let (k, v) = line.split_once(':').unwrap();
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_owned());
        if k == "content-length" {
            length = v.parse().unwrap();
        }
        headers.push((k, v));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let header = |name: &str| {
        headers
            .iter()
            .find(|(k, _)| k == name)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };

    let (status, response): (u16, Vec<u8>) = match path.as_str() {
        "/hello" => (200, b"hello".to_vec()),
        "/echo" => (
            200,
            serde_json::json!({
                "method": method,
                "body": String::from_utf8_lossy(&body),
                "x-test": header("x-test"),
                "user-agent": header("user-agent"),
                "content-length": header("content-length"),
                "content-type": header("content-type"),
            })
            .to_string()
            .into_bytes(),
        ),
        "/slow" => {
            thread::sleep(Duration::from_secs(3));
            (200, b"late".to_vec())
        }
        "/missing" => (404, b"not here".to_vec()),
        "/binary" => (200, b"ok\xff".to_vec()),
        "/json" => (200, br#"{"n":5,"list":[1,2,3]}"#.to_vec()),
        "/big" => (200, vec![b'a'; 3_000_000]),
        "/stall" => {
            // Headers and part of the body, then nothing for a while.
            let _ = write!(
                stream,
                "HTTP/1.1 200 X\r\nContent-Length: 100000\r\nConnection: close\r\n\r\n"
            );
            let _ = stream.write_all(&[b'x'; 1000]);
            let _ = stream.flush();
            thread::sleep(Duration::from_secs(3));
            return;
        }
        _ => (500, Vec::new()),
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        response.len()
    );
    let _ = stream.write_all(&response);
}

// ---------------------------------------------------------------- host side

static ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

extern "C" fn logger(_amx: *const c_void, message: *const c_char) {
    let m = unsafe { CStr::from_ptr(message) }
        .to_string_lossy()
        .into_owned();
    ERRORS.lock().unwrap().push(m);
}

extern "C" fn printer(message: *const c_char) {
    print!("{}", unsafe { CStr::from_ptr(message) }.to_string_lossy());
}

fn take_errors() -> Vec<String> {
    std::mem::take(&mut *ERRORS.lock().unwrap())
}

const AMX: *const c_void = std::ptr::null();

/// What a handler saw, gathered by calling natives from inside it.
#[derive(Debug, Clone, Default)]
struct Seen {
    user_data: Cell,
    state: Cell,
    status: Cell,
    body: String,
    error: String,
    was_active: Cell,
    json: Cell,
    json_again: Cell,
    json_error: String,
}

thread_local! {
    static SEEN: RefCell<Vec<Seen>> = const { RefCell::new(Vec::new()) };
    static ACTIVE_CHECK: RefCell<Cell> = const { RefCell::new(0) };
    /// Makes the handler call grip_json_parse_response_body (twice).
    static PARSE: RefCell<bool> = const { RefCell::new(false) };
}

fn read_buffer(f: impl FnOnce(*mut c_char, Cell) -> Cell) -> String {
    let mut buf = vec![0 as c_char; 4097];
    f(buf.as_mut_ptr(), 4096);
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

extern "C" fn handler(_forward: Cell, user_data: Cell) {
    let state = grip_get_response_state(AMX);
    let mut seen = Seen {
        user_data,
        state,
        ..Default::default()
    };
    if state == 3 {
        seen.status = grip_get_response_status_code(AMX);
        seen.body = read_buffer(|b, n| unsafe { grip_get_response_body_string(AMX, b, n) });
    } else {
        seen.error = read_buffer(|b, n| unsafe { grip_get_error_description(AMX, b, n) });
    }
    if state == 3 && PARSE.with(|p| *p.borrow()) {
        seen.json_error = read_buffer(|b, n| {
            seen.json = unsafe { grip_json_parse_response_body(AMX, b, n) };
            seen.json
        });
        // A second call parses the body again and still works.
        let mut err = vec![0 as c_char; 129];
        seen.json_again = unsafe { grip_json_parse_response_body(AMX, err.as_mut_ptr(), 128) };
    }
    seen.was_active = grip_is_request_active(ACTIVE_CHECK.with(|c| *c.borrow()));
    SEEN.with(|s| s.borrow_mut().push(seen));
}

fn request(url: &str, body: Cell, kind: Cell, options: Cell, user_data: Cell) -> Cell {
    let url = CString::new(url).unwrap();
    unsafe {
        grip_request(
            AMX,
            0,
            url.as_ptr(),
            body,
            kind,
            Some(handler),
            options,
            user_data,
        )
    }
}

fn request_to_file(url: &str, file: &std::path::Path, options: Cell, user_data: Cell) -> Cell {
    let url = CString::new(url).unwrap();
    let file = CString::new(file.to_str().unwrap()).unwrap();
    unsafe {
        grip_request_to_file(
            AMX,
            0,
            url.as_ptr(),
            -1,
            0,
            file.as_ptr(),
            Some(handler),
            options,
            user_data,
        )
    }
}

fn parse_file_async(file: &std::path::Path, user_data: Cell) -> Cell {
    let file = CString::new(file.to_str().unwrap()).unwrap();
    unsafe { grip_json_parse_file_async(AMX, 0, file.as_ptr(), Some(handler), user_data) }
}

fn json_number(obj: Cell, key: &str) -> Cell {
    unsafe { grip_json_object_get_number(AMX, obj, c(key).as_ptr(), false) }
}

fn part_files(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".part"))
        .collect()
}

/// Runs frames until `n` handlers have run (or 10 s pass).
fn pump(n: usize) -> Vec<Seen> {
    let start = Instant::now();
    while SEEN.with(|s| s.borrow().len()) < n && start.elapsed() < Duration::from_secs(10) {
        grip_process_request();
        thread::sleep(Duration::from_millis(5));
    }
    SEEN.with(|s| std::mem::take(&mut *s.borrow_mut()))
}

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

#[test]
fn natives_end_to_end() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    thread::spawn(move || serve(listener));

    let dir = std::env::temp_dir().join(format!("grip-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let ini = dir.join("grip.ini");
    // Dispatch every frame, one handler at a time, to check the budget logic.
    std::fs::write(
        &ini,
        "[queue]\ncallbacks-per-frame = 1\nmicroseconds-delay-between-attempts = 0\n",
    )
    .unwrap();
    assert!(unsafe { grip_init(logger, printer, c(ini.to_str().unwrap()).as_ptr()) });
    assert!(grip_is_initialized());

    // Plain GET.
    let id = request(&format!("{base}/hello"), -1, 0, -1, 42);
    assert!(id > 0);
    assert_eq!(grip_is_request_active(id), 1);
    let seen = pump(1);
    assert_eq!(seen.len(), 1);
    assert_eq!(
        (seen[0].user_data, seen[0].state, seen[0].status),
        (42, 3, 200)
    );
    assert_eq!(seen[0].body, "hello");
    assert_eq!(grip_is_request_active(id), 0);

    // POST with a JSON body, a header and the default user agent.
    let obj = grip_json_init_object(AMX);
    assert_eq!(
        unsafe {
            grip_json_object_set_string(AMX, obj, c("name").as_ptr(), c("Joe").as_ptr(), false)
        },
        1
    );
    let body = grip_body_from_json(AMX, obj, false, 100);
    let opts = grip_create_default_options(AMX, 5.0);
    assert_eq!(
        unsafe { grip_options_add_header(AMX, opts, c("X-Test").as_ptr(), c("yes").as_ptr()) },
        1
    );
    request(&format!("{base}/echo"), body, 1, opts, 7);
    let seen = pump(1);
    let echo: serde_json::Value = serde_json::from_str(&seen[0].body).unwrap();
    assert_eq!(echo["method"], "POST");
    assert_eq!(echo["body"], r#"{"name":"Joe"}"#);
    assert_eq!(echo["x-test"], "yes");
    assert!(echo["user-agent"].as_str().unwrap().starts_with("gRIP/"));

    // GET sends no body; POST without a body still says Content-Length: 0.
    request(&format!("{base}/echo"), -1, 0, -1, 1);
    request(&format!("{base}/echo"), -1, 1, -1, 2);
    let mut seen = pump(2);
    seen.sort_by_key(|s| s.user_data);
    let lengths: Vec<serde_json::Value> = seen
        .iter()
        .map(|s| {
            serde_json::from_str::<serde_json::Value>(&s.body).unwrap()["content-length"].clone()
        })
        .collect();
    assert_eq!(lengths, ["", "0"]);

    // Non-2xx statuses are successful responses; invalid UTF-8 is replaced.
    request(&format!("{base}/missing"), -1, 0, -1, 0);
    assert_eq!(pump(1)[0].status, 404);
    request(&format!("{base}/binary"), -1, 0, -1, 0);
    assert_eq!(pump(1)[0].body, "ok\u{fffd}");

    // Many requests at once (upstream #243): all succeed, in any order.
    for i in 0..40 {
        request(&format!("{base}/hello"), -1, 0, -1, i);
    }
    let seen = pump(40);
    assert_eq!(seen.len(), 40);
    assert!(
        seen.iter().all(|s| s.state == 3 && s.body == "hello"),
        "{seen:?}"
    );

    // Timeout.
    let short = grip_create_default_options(AMX, 0.2);
    request(&format!("{base}/slow"), -1, 0, short, 0);
    let seen = pump(1);
    assert_eq!(seen[0].state, 4);
    assert_eq!(seen[0].error, "Request timed out");

    // Cancellation: the handler still runs, with the Cancelled state, and the
    // request no longer counts as active.
    let id = request(&format!("{base}/slow"), -1, 0, -1, 0);
    assert_eq!(grip_cancel_request(AMX, id), 1);
    assert_eq!(grip_is_request_active(id), 0);
    assert_eq!(grip_cancel_request(AMX, id), 0);
    assert!(take_errors()[0].contains("already finished or been cancelled"));
    let seen = pump(1);
    assert_eq!(seen[0].state, 1);
    assert_eq!(seen[0].error, "Request was cancelled");

    // Inside its own handler a request is no longer active.
    let id = request(&format!("{base}/hello"), -1, 0, -1, 0);
    ACTIVE_CHECK.with(|c| *c.borrow_mut() = id);
    assert_eq!(pump(1)[0].was_active, 0);

    // Connection errors (nothing listens on port 9) report the cause.
    request("http://127.0.0.1:9/", -1, 0, -1, 0);
    let seen = pump(1);
    assert_eq!(seen[0].state, 2);
    assert!(
        seen[0].error.contains("error sending request"),
        "{}",
        seen[0].error
    );

    // Bad input is a native error, not a crash.
    assert_eq!(request("not a url", -1, 0, -1, 0), 0);
    assert_eq!(request("ftp://example.com/", -1, 0, -1, 0), 0);
    assert_eq!(request(&format!("{base}/hello"), 9999, 0, -1, 0), 0);
    assert_eq!(request(&format!("{base}/hello"), -1, 9, -1, 0), 0);
    assert_eq!(
        unsafe { grip_options_add_header(AMX, opts, c("bad header").as_ptr(), c("x").as_ptr()) },
        0
    );
    assert_eq!(grip_create_default_options(AMX, -5.0), 0);
    assert_eq!(take_errors().len(), 6);
    assert_eq!(
        grip_get_response_state(AMX),
        0,
        "no response outside a handler"
    );
    assert_eq!(take_errors().len(), 1);

    // Upload from a file (#125): streamed, with a Content-Length.
    let up = dir.join("upload.txt");
    std::fs::write(&up, "from a file").unwrap();
    let file_body = unsafe { grip_body_from_file(AMX, c(up.to_str().unwrap()).as_ptr()) };
    assert!(file_body > 0);
    request(&format!("{base}/echo"), file_body, 1, -1, 0);
    let echo: serde_json::Value = serde_json::from_str(&pump(1)[0].body).unwrap();
    assert_eq!(echo["body"], "from a file");
    assert_eq!(echo["content-length"], "11");
    assert_eq!(
        unsafe { grip_body_from_file(AMX, c("/nonexistent").as_ptr()) },
        0
    );
    assert_eq!(
        unsafe { grip_body_from_file(AMX, c(dir.to_str().unwrap()).as_ptr()) },
        0
    );
    assert_eq!(take_errors().len(), 2);
    // A file that disappears before the request runs fails the request.
    let gone = dir.join("gone.txt");
    std::fs::write(&gone, "x").unwrap();
    let gone_body = unsafe { grip_body_from_file(AMX, c(gone.to_str().unwrap()).as_ptr()) };
    std::fs::remove_file(&gone).unwrap();
    request(&format!("{base}/echo"), gone_body, 1, -1, 0);
    let seen = pump(1);
    assert_eq!(seen[0].state, 2);
    assert!(seen[0].error.starts_with("Can't read"), "{}", seen[0].error);

    // Forms (#185). URL-encoded by default, which is what PHP's $_POST
    // reads; a Content-Type from the options is replaced by the form's.
    let form = grip_body_create_form(AMX, false);
    for (k, v) in [("id", "1"), ("email", "test@test.com"), ("note", "a b&c=ü")] {
        assert_eq!(
            unsafe { grip_body_form_add_field(AMX, form, c(k).as_ptr(), c(v).as_ptr()) },
            1
        );
    }
    let json_type = grip_create_default_options(AMX, -1.0);
    unsafe {
        grip_options_add_header(
            AMX,
            json_type,
            c("Content-Type").as_ptr(),
            c("application/json").as_ptr(),
        )
    };
    request(&format!("{base}/echo"), form, 1, json_type, 0);
    let echo: serde_json::Value = serde_json::from_str(&pump(1)[0].body).unwrap();
    assert_eq!(echo["content-type"], "application/x-www-form-urlencoded");
    assert_eq!(
        echo["body"],
        "id=1&email=test%40test.com&note=a+b%26c%3D%C3%BC"
    );
    // Files need a multipart form.
    assert_eq!(
        unsafe {
            grip_body_form_add_file(
                AMX,
                form,
                c("f").as_ptr(),
                c(up.to_str().unwrap()).as_ptr(),
                c("").as_ptr(),
                c("").as_ptr(),
            )
        },
        0
    );
    assert!(take_errors()[0].contains("multipart"));
    // Multipart: fields and a file, streamed, with a Content-Length.
    let form = grip_body_create_form(AMX, true);
    unsafe {
        grip_body_form_add_field(AMX, form, c("email").as_ptr(), c("test@test.com").as_ptr());
        assert_eq!(
            grip_body_form_add_file(
                AMX,
                form,
                c("upload").as_ptr(),
                c(up.to_str().unwrap()).as_ptr(),
                c("").as_ptr(),
                c("text/plain").as_ptr(),
            ),
            1
        );
    }
    request(&format!("{base}/echo"), form, 1, json_type, 0);
    let echo: serde_json::Value = serde_json::from_str(&pump(1)[0].body).unwrap();
    let ctype = echo["content-type"].as_str().unwrap();
    assert!(
        ctype.starts_with("multipart/form-data; boundary="),
        "{ctype}"
    );
    let body = echo["body"].as_str().unwrap();
    assert!(
        body.contains("name=\"email\"\r\n\r\ntest@test.com\r\n"),
        "{body}"
    );
    assert!(
        body.contains("name=\"upload\"; filename=\"upload.txt\"\r\nContent-Type: text/plain\r\n\r\nfrom a file\r\n"),
        "{body}"
    );
    assert_eq!(
        echo["content-length"]
            .as_str()
            .unwrap()
            .parse::<usize>()
            .unwrap(),
        body.len()
    );
    // Bad input.
    unsafe {
        assert_eq!(
            grip_body_form_add_field(AMX, file_body, c("a").as_ptr(), c("b").as_ptr()),
            0
        );
        assert_eq!(
            grip_body_form_add_file(
                AMX,
                form,
                c("f").as_ptr(),
                c("/nonexistent").as_ptr(),
                c("").as_ptr(),
                c("").as_ptr()
            ),
            0
        );
        assert_eq!(
            grip_body_form_add_file(
                AMX,
                form,
                c("f").as_ptr(),
                c(up.to_str().unwrap()).as_ptr(),
                c("").as_ptr(),
                c("not a type").as_ptr()
            ),
            0
        );
    }
    let errors = take_errors();
    assert_eq!(errors.len(), 3, "{errors:?}");
    assert!(errors[0].contains("not a form"));

    // Download to a file (#125). A 2xx body replaces the file and is not
    // kept in memory.
    let dl = dir.join("dl.txt");
    std::fs::write(&dl, "old").unwrap();
    assert!(request_to_file(&format!("{base}/hello"), &dl, -1, 1) > 0);
    let seen = pump(1);
    assert_eq!((seen[0].state, seen[0].status), (3, 200));
    assert_eq!(seen[0].body, "");
    assert_eq!(std::fs::read_to_string(&dl).unwrap(), "hello");
    // Other statuses leave the file alone; the body is there to read.
    request_to_file(&format!("{base}/missing"), &dl, -1, 2);
    let seen = pump(1);
    assert_eq!((seen[0].status, seen[0].body.as_str()), (404, "not here"));
    assert_eq!(std::fs::read_to_string(&dl).unwrap(), "hello");
    // A large body.
    let big = dir.join("big.bin");
    request_to_file(&format!("{base}/big"), &big, -1, 3);
    assert_eq!(pump(1)[0].state, 3);
    assert_eq!(std::fs::metadata(&big).unwrap().len(), 3_000_000);
    // A timeout or cancel halfway through the body leaves the target as it
    // was and no temporary file behind.
    request_to_file(&format!("{base}/stall"), &dl, short, 4);
    assert_eq!(pump(1)[0].state, 4);
    let id = request_to_file(&format!("{base}/stall"), &dl, -1, 5);
    thread::sleep(Duration::from_millis(300));
    grip_cancel_request(AMX, id);
    assert_eq!(pump(1)[0].state, 1);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(std::fs::read_to_string(&dl).unwrap(), "hello");
    assert!(part_files(&dir).is_empty(), "{:?}", part_files(&dir));
    // Bad targets are native errors.
    assert_eq!(
        request_to_file(&format!("{base}/hello"), &dir.join("no/such/dir/f"), -1, 0),
        0
    );
    assert_eq!(request_to_file(&format!("{base}/hello"), &dir, -1, 0), 0);
    assert_eq!(take_errors().len(), 2);

    // JSON parsed on a worker thread (#124). The handler's first
    // grip_json_parse_response_body takes the parsed value; a second one
    // parses again.
    let parse_opts = grip_create_default_options(AMX, -1.0);
    assert_eq!(grip_options_parse_json(AMX, parse_opts, true), 1);
    PARSE.with(|p| *p.borrow_mut() = true);
    request(&format!("{base}/json"), -1, 0, parse_opts, 0);
    let seen = pump(1);
    assert!(seen[0].json > 0 && seen[0].json_again > 0, "{seen:?}");
    assert_eq!(json_number(seen[0].json, "n"), 5);
    assert_eq!(grip_json_equals(AMX, seen[0].json, seen[0].json_again), 1);
    // A body that is not JSON: the error goes to the buffer.
    request(&format!("{base}/hello"), -1, 0, parse_opts, 0);
    let seen = pump(1);
    assert_eq!(seen[0].json, 0);
    assert!(
        seen[0].json_error.contains("expected value"),
        "{}",
        seen[0].json_error
    );
    assert!(take_errors().is_empty());

    // A JSON file parsed on a worker thread (#124).
    let data = dir.join("data.json");
    std::fs::write(&data, r#"{"n":7}"#).unwrap();
    let id = parse_file_async(&data, 11);
    assert!(id > 0);
    assert_eq!(grip_is_request_active(id), 1);
    let seen = pump(1);
    assert_eq!(
        (seen[0].user_data, seen[0].state, seen[0].status),
        (11, 3, 0)
    );
    assert_eq!(json_number(seen[0].json, "n"), 7);
    assert_eq!(seen[0].body, r#"{"n":7}"#);
    parse_file_async(&dir.join("missing.json"), 0);
    let seen = pump(1);
    assert_eq!(seen[0].state, 2);
    assert!(seen[0].error.starts_with("Can't read"), "{}", seen[0].error);
    std::fs::write(&data, "{oops").unwrap();
    parse_file_async(&data, 0);
    let seen = pump(1);
    assert_eq!((seen[0].state, seen[0].json), (3, 0));
    assert!(seen[0].json_error.contains("key must be a string"));
    let id = parse_file_async(&data, 0);
    assert_eq!(grip_cancel_request(AMX, id), 1);
    assert_eq!(pump(1)[0].state, 1);
    PARSE.with(|p| *p.borrow_mut() = false);
    assert!(take_errors().is_empty());

    // Map change: in-flight requests are dropped without running handlers,
    // and old handles stop working.
    request(&format!("{base}/slow"), -1, 0, -1, 0);
    grip_deinit();
    assert!(!grip_is_initialized());
    assert!(unsafe { grip_init(logger, printer, c(ini.to_str().unwrap()).as_ptr()) });
    assert_eq!(grip_json_get_type(AMX, obj), 0);
    assert!(take_errors()[0].contains("Invalid JSON handle"));
    let id = request(&format!("{base}/hello"), -1, 0, -1, 5);
    let mut seen = pump(1);
    // Give the dropped request's (stale) cancellation time to arrive too.
    for _ in 0..40 {
        grip_process_request();
        thread::sleep(Duration::from_millis(5));
    }
    seen.extend(pump(0));
    assert_eq!(
        seen.len(),
        1,
        "only the new request runs its handler: {seen:?}"
    );
    assert_eq!(seen[0].user_data, 5);
    assert!(id > 0);

    // JSON natives through the C interface.
    let mut err = vec![0 as c_char; 129];
    let empty = unsafe { grip_json_parse_string(AMX, c("{ }").as_ptr(), err.as_mut_ptr(), 128) };
    assert!(empty > 0);
    // Upstream #155: a missing key is simply "no".
    assert_eq!(
        unsafe { grip_json_object_has_value(AMX, empty, c("someKey").as_ptr(), 7, false) },
        0
    );
    assert!(take_errors().is_empty());
    let bad = unsafe { grip_json_parse_string(AMX, c("{oops").as_ptr(), err.as_mut_ptr(), 128) };
    assert_eq!(bad, 0);
    assert!(
        unsafe { CStr::from_ptr(err.as_ptr()) }
            .to_str()
            .unwrap()
            .contains("key must be a string")
    );
    assert!(
        take_errors().is_empty(),
        "parse errors go to the buffer only"
    );
    let missing = unsafe {
        grip_json_parse_file(AMX, c("/nonexistent.json").as_ptr(), err.as_mut_ptr(), 128)
    };
    assert_eq!(missing, 0);
    assert!(take_errors().is_empty());

    let f = grip_json_init_float(AMX, 1.5);
    assert_eq!(f32::from_bits(grip_json_get_float(AMX, f) as u32), 1.5);
    let arr = grip_json_init_array(AMX);
    assert_eq!(
        grip_json_array_append_value(AMX, arr, arr),
        0,
        "cycles are refused"
    );
    assert_eq!(
        grip_json_array_remove(AMX, arr, 3),
        0,
        "no panic out of bounds"
    );
    assert_eq!(take_errors().len(), 2);
    let copy = grip_json_deep_copy(AMX, empty);
    assert!(copy > 0);
    assert_eq!(grip_json_equals(AMX, copy, empty), 1);

    let path = dir.join("out.json");
    unsafe { grip_json_object_set_number(AMX, copy, c("a.b").as_ptr(), 3, true) };
    assert_eq!(
        unsafe {
            grip_json_serial_to_file(AMX, copy, c(path.to_str().unwrap()).as_ptr(), false, 100)
        },
        1
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), r#"{"a":{"b":3}}"#);
    assert_eq!(
        unsafe { grip_json_object_remove(AMX, copy, c("a.b").as_ptr(), true) },
        1
    );
    assert_eq!(grip_json_serial_size(AMX, copy, false, true, 100), 9); // {"a":{}} + NUL

    assert!(take_errors().is_empty());
    grip_shutdown();
    assert!(!grip_is_initialized());
    let _ = std::fs::remove_dir_all(&dir);
}
