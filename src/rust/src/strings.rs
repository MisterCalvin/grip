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

//! Strings crossing the C boundary.

use std::ffi::{CStr, c_char};

use crate::{Cell, NativeResult};

/// Reads a NUL-terminated string from C.
///
/// Bytes that are not valid UTF-8 are replaced with U+FFFD instead of failing
/// the whole native. Half-Life cuts player names at a byte limit, which can
/// split a multi-byte character, and such a name should not make
/// `grip_json_object_set_string` fail.
///
/// # Safety
/// `ptr` must be null or point to a NUL-terminated string.
pub unsafe fn read_str(ptr: *const c_char, what: &str) -> NativeResult<String> {
    Ok(String::from_utf8_lossy(unsafe { read_bytes(ptr, what)? }).into_owned())
}

/// Reads a NUL-terminated byte string from C without any UTF-8 checks.
///
/// # Safety
/// `ptr` must be null or point to a NUL-terminated string that outlives the
/// returned slice.
pub unsafe fn read_bytes<'a>(ptr: *const c_char, what: &str) -> NativeResult<&'a [u8]> {
    if ptr.is_null() {
        return Err(format!("{what} is a null pointer"));
    }
    Ok(unsafe { CStr::from_ptr(ptr) }.to_bytes())
}

/// Copies `source` into a C buffer that holds `maxlen` characters plus the
/// terminating NUL (the buffer is `maxlen + 1` bytes, as the C++ glue
/// allocates it).
///
/// The copy is cut at a character boundary so the plugin never receives half
/// of a UTF-8 sequence. Returns the number of bytes written, not counting the
/// NUL.
///
/// # Safety
/// `dest` must point to at least `maxlen + 1` writable bytes.
pub unsafe fn write_str(dest: *mut c_char, maxlen: Cell, source: &str) -> NativeResult<Cell> {
    let maxlen = usize::try_from(maxlen)
        .map_err(|_| format!("Buffer size {maxlen} should be greater than or equal to zero"))?;
    if dest.is_null() {
        return Err("Output buffer is a null pointer".to_owned());
    }
    let len = floor_char_boundary(source, maxlen);
    unsafe {
        std::ptr::copy_nonoverlapping(source.as_ptr(), dest.cast::<u8>(), len);
        *dest.add(len) = 0;
    }
    Ok(len as Cell)
}

/// The largest index `<= max` that falls on a character boundary of `s`.
fn floor_char_boundary(s: &str, max: usize) -> usize {
    if max >= s.len() {
        return s.len();
    }
    (0..=max)
        .rev()
        .find(|&i| s.is_char_boundary(i))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn copy(source: &str, maxlen: Cell) -> (NativeResult<Cell>, Vec<u8>) {
        let mut buf = vec![0x7f as c_char; (maxlen.max(0) + 1) as usize];
        let r = unsafe { write_str(buf.as_mut_ptr(), maxlen, source) };
        let bytes = buf
            .iter()
            .map(|&c| c as u8)
            .take_while(|&b| b != 0)
            .collect();
        (r, bytes)
    }

    #[test]
    fn copies_and_terminates() {
        assert_eq!(copy("hello", 10), (Ok(5), b"hello".to_vec()));
        assert_eq!(copy("hello", 3), (Ok(3), b"hel".to_vec()));
        assert_eq!(copy("hello", 0), (Ok(0), vec![]));
    }

    #[test]
    fn never_splits_a_character() {
        // "é" is two bytes; a 2-byte buffer cannot hold "aé".
        assert_eq!(copy("aé", 2), (Ok(1), b"a".to_vec()));
        assert_eq!(copy("aé", 3), (Ok(3), "aé".as_bytes().to_vec()));
    }

    #[test]
    fn rejects_negative_size() {
        let mut buf = [0 as c_char; 1];
        assert!(unsafe { write_str(buf.as_mut_ptr(), -1, "x") }.is_err());
    }

    #[test]
    fn reads_invalid_utf8_lossily() {
        let raw = b"ab\xc3\0";
        let s = unsafe { read_str(raw.as_ptr().cast(), "name") }.unwrap();
        assert_eq!(s, "ab\u{fffd}");
        assert!(unsafe { read_str(std::ptr::null(), "name") }.is_err());
    }
}
