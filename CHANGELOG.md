# Changelog

All notable changes to gRIP are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

Issue numbers (#NNN) refer to the original project,
[In-line/grip](https://github.com/In-line/grip/issues).

## Unreleased

### Added

- File transfers that run in the background (#125):
  - `grip_body_from_file` sends a file as a request body. It is read in
    pieces while the request is sent, so a large upload neither stalls the
    server nor sits in memory.
  - `grip_request_to_file` saves a successful (2xx) response body to a file
    in the same way. It is written under a temporary name and renamed into
    place once complete, so the file is never left half-written; a timeout,
    cancel or error leaves the old file as it was. Other statuses leave the
    file alone and keep the body in memory, so the handler can read the
    server's error message.
- Form bodies (#185): `grip_body_create_form` with
  `grip_body_form_add_field`, sent as `application/x-www-form-urlencoded`
  (what PHP's `$_POST` reads), or as `multipart/form-data` with
  `.multipart = true`, which also takes files through
  `grip_body_form_add_file` (streamed like `grip_body_from_file`). gRIP sets
  the Content-Type header, boundary included.
- JSON parsing that runs in the background (#124):
  - `grip_options_parse_json` parses response bodies on a worker thread.
    The handler's `grip_json_parse_response_body` then returns the value
    without parsing on the server's thread: for a 1.5 MB body that call
    drops from about 100 ms to under a microsecond.
  - `grip_json_parse_file_async` reads and parses a JSON file on a worker
    thread and runs a handler, which works like a request handler and can be
    cancelled like one.

## 1.0.0 - Unreleased

The Rust core was rewritten on current libraries (Tokio 1, reqwest 0.13,
rustls 0.23). The natives and `grip.inc` keep the same names and parameters,
so existing plugins load without recompiling, but several natives now behave
as documented where 0.1.5 did not; see [Changed](#changed).

### Fixed

- **Every request failed, or the server aborted at startup, on hosts whose
  `/etc/resolv.conf` has `options trust-ad`.** systemd-resolved writes that
  option on Ubuntu 20.04 and later and current Debian. gRIP 0.1.5 used
  trust-dns 0.11, whose resolv.conf parser rejected the option; inside HLDS
  that panic aborted the whole server. Host names are now resolved by the
  operating system (`getaddrinfo`), so `/etc/hosts`, nsswitch and every
  resolv.conf option work as for the rest of the server. Hosts no longer
  need resolv.conf edits.
- Only one response handler ran per dispatch, whatever
  `callbacks-per-frame` said, so responses piled up under load (for example
  when a full server changes map) (#243).
- Crashes in the HTTP thread pool and in the JSON cycle collector,
  especially around map changes (#150). The HTTP runtime is now created once
  and kept for the life of the module, and JSON values no longer need a
  garbage collector.
- Panics no longer cross into the engine. A Rust panic inside a native
  (for example `grip_json_array_remove` with an index out of range, or an
  invalid header name) used to abort the server; every native now reports a
  native error instead (#118).
- A missing or broken `grip.ini` aborted the server; now each problem is
  printed to the console and the default is used.
- `grip_json_object_has_value` raised a native error for a missing key
  instead of returning false (#155).
- `grip_json_deep_copy` was declared in `grip.inc` but never registered,
  so a plugin that used it failed to load.
- `grip_json_object_remove` ignored its `dot_not` parameter.
- `grip_json_validate` compared key order and top-level types only; it now
  follows its documentation (parson semantics): extra keys are allowed,
  nested values are checked, `{}`, `[]` and `null` in the schema accept
  anything of their kind.
- The `grip_json_array_replace_real` and `grip_json_array_append_real`
  macros expanded to the wrong parameters.
- `grip_get_error_description` raised a native error for cancelled
  requests, which aborted the handler; it now returns "Request was cancelled".
- The float getters returned garbage when they failed; they now return 0.0.
- `grip_request` leaked the handler's forward when it failed.
- An empty POST or PUT now sends `Content-Length: 0` (some servers answer
  411 Length Required without it), and a GET no longer sends an empty body.
- Undefined behaviour from aliased references to the global module state
  (#106) and from C string handling (#107).
- On Windows, the Rust library is now linked with every system library it
  needs (`bcrypt`, `dbghelp` and `synchronization` were missing).

### Added

- `[http]` section in `grip.ini`: `connect-timeout`, `pool-idle-timeout`,
  `proxy` (HTTP, HTTPS or SOCKS5), `user-agent` and `max-redirects` (#132).
  Without `proxy`, the `HTTP_PROXY`, `HTTPS_PROXY` and `NO_PROXY` environment
  variables are used.
- TLS trusts the host's certificate store in addition to the bundled
  Mozilla roots, so a private CA installed on the host works.
- HTTP/2, gzip-compressed responses and a default `User-Agent: gRIP/1.0.0`.
- Tests: Rust unit tests, an end-to-end test of every native against a
  local HTTP server, and a plugin test suite that runs on a stock HLDS in a
  container (`tests/amxx/`) (#116, #117).
- `docker/Dockerfile.sniper-rust`, the Linux build image, and a CI job that
  runs the formatter, Clippy and the tests.

### Changed

- **Requirements:** Linux servers need glibc 2.31 or newer (Debian 11,
  Ubuntu 20.04 and later). The module is built with the Steam Runtime 3
  "sniper" SDK and Rust 1.100 instead of the Scout SDK and Rust 1.63.
- Natives that copy a string into a buffer (`grip_get_response_body_string`,
  `grip_json_*_get_string`, `grip_json_serial_to_string`,
  `grip_get_error_description`, `grip_json_object_get_name`) return the
  number of bytes written, as documented, instead of the length of the
  whole source string. Copies are never cut inside a UTF-8 character.
- Strings from plugins that are not valid UTF-8 (for example a player name
  that Half-Life cut in the middle of a character) are stored with U+FFFD
  instead of failing the native. Response bodies are read the same way.
- Inside its own handler a request is no longer active:
  `grip_is_request_active` returns 0 there, and `grip_cancel_request` on a
  request that has finished or was already cancelled is a native error.
- A response that arrives after the plugin cancelled the request is
  reported as cancelled.
- `grip_json_*_get_number` truncate a fraction toward zero (as AMX Mod X's
  `json_get_number` does) instead of failing, and fail for numbers that do
  not fit in a cell instead of wrapping silently.
- With dot notation, the `grip_json_object_set_*` natives create missing
  objects along the path, as AMX Mod X's json.inc does.
- Storing a JSON value inside itself or one of its own children is a
  native error. These cycles used to be allowed and needed a cycle collector.
- JSON nested deeper than `recursion_limit` is an error when serializing,
  instead of being cut off silently.
- `grip_json_parse_file` reports a file it can't read in the error buffer,
  like a parse error, instead of raising a native error.
- `grip_json_serial_to_file` writes a temporary file and renames it into
  place, so a crash never leaves a half-written file.
- `grip_json_init_float` and the other float setters store the value
  through its shortest decimal form: 0.1 is written as `0.1`, not
  `0.10000000149011612`.
- `grip_json_equals` ignores key order and compares numbers with a 1e-6
  tolerance, as AMX Mod X does.
- Native error messages say what went wrong and how to fix it.
- AMBuild takes the Rust library's system libraries from rustc instead of a
  hard-coded list.

### Removed

- trust-dns, error-chain (#51), bacon_rajan_cc and the other 2019-era
  dependencies, the unused `src/cpp/helper/` copies, and the CMake leftovers
  (#241).
