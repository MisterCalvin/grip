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

//! Rust core of the gRIP AMX Mod X module.
//!
//! The C++ glue (`src/cpp/main.cpp`) owns the AMX Mod X side: it turns native
//! parameters into plain C values and calls the `grip_*` functions exported
//! from [`ffi`]. Everything below runs on the server's main thread, except the
//! HTTP work in [`http`], which runs on a private Tokio runtime and reports
//! back through a channel that the main thread drains once per frame.

pub mod config;
pub mod ffi;
pub mod handles;
pub mod http;
pub mod json;
pub mod state;
pub mod strings;

/// A Pawn cell. gRIP is only built for 32-bit targets, where a cell is 32 bits.
pub type Cell = i32;

/// Errors reported to plugins as native errors. The text is shown verbatim in
/// the AMX Mod X error log, so it should say what the plugin did wrong.
pub type NativeResult<T> = Result<T, String>;
