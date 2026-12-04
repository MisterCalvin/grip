# GoldSrc Rest In Pawn (gRIP)

An AMX Mod X module that gives Pawn plugins an asynchronous HTTP(S) client
and a JSON API. Requests never block the server: a plugin starts one, and a
handler runs on a later frame with the result.

This is a maintained fork of [In-line/grip](https://github.com/In-line/grip)
(no longer developed). Version 1.0.0 rewrote the Rust core on current
libraries and fixed long-standing bugs; see [CHANGELOG.md](CHANGELOG.md).

## Requirements

- AMX Mod X 1.8.2 or newer, on Metamod or Metamod-P.
- Linux: glibc 2.31 or newer (Debian 11, Ubuntu 20.04 and later).
- Windows: the 32-bit build (`grip_amxx.dll`).

## Installation

Download `grip-<version>-linux.zip` or `grip-<version>-windows.zip` from
[Releases](https://github.com/MisterCalvin/grip/releases) and copy its
`addons/amxmodx/` into the game directory: the module
(`modules/grip_amxx_i386.so` or `modules/grip_amxx.dll`), `configs/grip.ini`
and `scripting/include/grip.inc`. Plugins load the module themselves through
`#pragma reqlib grip`; it does not need a line in `modules.ini`.

`grip.ini` holds the dispatch settings and the HTTP options (timeouts, proxy,
User-Agent). Every key is optional and documented in the file.

## Using it

```pawn
#include <amxmodx>
#include <grip>

public plugin_init()
{
    grip_request("https://example.com/api/status", Empty_GripBody,
        GripRequestTypeGet, "on_status");
}

public on_status()
{
    if (grip_get_response_state() != GripResponseStateSuccessful) {
        new error[256];
        grip_get_error_description(error, charsmax(error));
        log_amx("Request failed: %s", error);
        return;
    }

    new error[128];
    new GripJSONValue:json = grip_json_parse_response_body(error, charsmax(error));
    if (json == Invalid_GripJSONValue) {
        log_amx("Not JSON: %s", error);
        return;
    }
    // ... read values with grip_json_object_get_string() and friends ...
    grip_destroy_json_value(json);
}
```

Every native is documented in `grip.inc`.

Files, forms and large JSON:

```pawn
// Save a download straight to a file (the folder must exist).
grip_request_to_file("https://example.com/maps/de_dust.bsp", Empty_GripBody,
    GripRequestTypeGet, "maps/de_dust.bsp", "on_download");

// Upload a file.
new GripBody:body = grip_body_from_file("addons/amxmodx/logs/error.log");
grip_request("https://example.com/upload", body, GripRequestTypePost, "on_upload");
grip_destroy_body(body);

// Post a form, as an HTML form would (PHP's $_POST sees the fields).
new GripBody:form = grip_body_create_form();
grip_body_form_add_field(form, "email", "test@test.com");
grip_request("https://example.com/register.php", form, GripRequestTypePost, "on_register");
grip_destroy_body(form);

// Parse a big JSON response on a worker thread; the handler's
// grip_json_parse_response_body() then returns it at once.
new GripRequestOptions:options = grip_create_default_options();
grip_options_parse_json(options);
grip_request("https://example.com/api/players", Empty_GripBody,
    GripRequestTypeGet, "on_players", options);
grip_destroy_options(options);

// Parse a big JSON file on a worker thread.
grip_json_parse_file_async("addons/amxmodx/data/stats.json", "on_stats");
```

## Building

**Linux:** build the Steam Runtime 3 "sniper" image from
`docker/Dockerfile.sniper-rust` (Rust and AMBuild on the sniper SDK, so the
module runs on glibc 2.31 and newer), then build in it with
[hlsdk](https://github.com/alliedmodders/hlsdk) and
[metamod-hl1](https://github.com/alliedmodders/metamod-hl1) checked out next
to the repository:

```sh
docker build -f docker/Dockerfile.sniper-rust -t grip-build docker/
docker run --rm -u "$(id -u):$(id -g)" -v "$PWD/..:/src" -w /src/grip grip-build sh -c '
  mkdir -p build && cd build &&
  python3 ../configure.py --enable-optimize --hlsdk=../../hlsdk --metamod=../../metamod-hl1 &&
  ambuild'
```

The module is `build/grip_amxx_i386/grip_amxx_i386.so`.

AMBuild builds the Rust library (`src/rust`) with Cargo first. Cargo also
regenerates `src/cpp/ffi.h` from the Rust code; commit it when it changes.

gRIP needs Rust 1.85 or newer (`rust-version` in `src/rust/Cargo.toml`). It
does not pin a toolchain; the build image chooses the Rust release.

GitHub Actions (`.github/workflows/build.yml`) builds both platforms on
every push and pull request and keeps the result as a run artifact. Pushing
a `vX.Y.Z` tag that matches `src/rust/Cargo.toml` also publishes a release,
with the tag's `CHANGELOG.md` section as its text.

**Windows:** the same `configure.py` and `ambuild` commands in a Visual
Studio 2022 x86 developer shell, with Python, AMBuild, Rust and the
`i686-pc-windows-msvc` target. The module is
`build/grip_amxx/grip_amxx.dll`.

## Testing

```sh
cd src/rust
cargo test --target i686-unknown-linux-gnu          # unit and native tests
cargo test --target i686-unknown-linux-gnu --test dns -- --ignored   # real DNS + HTTPS
```

`tests/amxx/run.sh path/to/grip_amxx_i386.so` runs the plugin test suite
(`tests/amxx/grip_test.sma`) on a stock Half-Life dedicated server with
Metamod and AMX Mod X, in a container. The script lists the inputs it needs.

## Background

*From the original author, Alik Aslanyan.*

GRIP started as an effort to make an asynchronous REST API for Pawn.  

Months ago I was invited to participate in the GameX project initiative. GameX was striving to create a modern administrating system for HLDS. To do this many problems queued up, waiting to be solved. One of the major challenges was the interaction with the database. 

A long time ago before GRIP and GameX, web-server and HLDS modified database direcly. It was a crude and a brutal approach, which is one of the sources of todays problems. 
GRIP was created to fill this gap, by providing asynchronous REST Client for Pawn. Database access and modification, with the server-specific code are deligated to the server and encapsulated in REST API, which is a sophysticated and modern approach.

Before we proceed, I should mention that HLDS and Pawn operate on the main thread. Generally code isn't concurrent. 

So to sum up there are 3 key requirements for the GRIP. 
1) Low-latency
2) Asynchronous API
3) Support for the modern web standards.
4) Builtin JSON support (to bypass limits on the AMXX buffer sizes)

Solutions implemented before, usually achieved only second requirement or just basically nothing. They used raw sockets and blocked the main thread for the IO. 
To solve blocking problem requests were dispatched to another thread (See for SQL_ThreadQuery for example). This approach has several problems. One of them is the difficulty on concurrent and safe programming in C++. To speed up things, thread pool should be written. To write a fast thread pool you need to be a highly professional programmer... This is just a mess! 

Why don't use modern programming language which is as fast as C++, but is safe, has greater libraries and tooling support? Yeah, basically no reasons to not to.  

Rust has many libraries dedicated to high-performance HTTP(s) requests, implemented (at the lowest level) using non-blocking sockets. It is extremely easy to write something in Rust, which is otherwise nearly impossible in C++. 

Thus, I, with the team of dedicated supporters give a birth to a GRIP. It supports modern web standards, will eventually support JSON and many other things..

### API 

To familiarize yourself with the API you need little to no knowledge about it's inner structure. You should be familiar with Pawn scripting language in the context of the AMX Mod X and REST API.

First of all, let's see whats the most important point. All the necessary optimizations are done under the hood, developer is exposed only to the high-level view of the things.

You start a request with the corresponding arguments and just after that, function returns immediately. There is no blocking and no way to achieve it by design.

Next I think it is important to describe idiomatic callback implementation. User is forced to provide completion handler, which is guaranteed to be called in the case of success, timeout, cancelation, etc.. Requests completion order is unspecified. On completion, response status should be checked. No function silently failes. it is strict API which forces users to consider all cases. All network requests are done simultaneously in the implementation specified order.

JSON API tries to mimic corresponding `json.inc` file from AMX Mod X. Some things were removed/changed, because in my opinion they are bad design choices. Such dangerous components should rarely cause compilation errors in the plugin, but in the majority of the cases gRIP JSON API is drop-in replacemant of AMX Mod X `json.inc` .

Anyway they are some fundamental places where my point of view and that of AMX Mod X JSON implementation diverge drastically. Here is semi-complete list of such [problems](https://github.com/alliedmodders/amxmodx/issues?q=is%3Aissue+sort%3Aupdated-desc+json+author%3AIn-line).
