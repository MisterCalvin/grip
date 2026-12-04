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

//! The JSON values behind `GripJSONValue` handles.
//!
//! Values have reference semantics, like AMX Mod X's json.inc: a handle from
//! `grip_json_object_get_value` points at the same node as its parent's
//! member, so changing one changes the other, and `grip_json_object_set_value`
//! stores the given node itself, not a copy. Nodes are reference counted.
//! Inserting a node into itself or into one of its own descendants is refused,
//! so the graph never has cycles and reference counting frees everything (the
//! old implementation needed a cycle collector for this).

use std::cell::RefCell;
use std::rc::Rc;

use indexmap::IndexMap;
use serde_json::Number;

use crate::{Cell, NativeResult};

pub type Node = Rc<RefCell<Value>>;
pub type Map = IndexMap<String, Node>;

#[derive(Debug)]
pub enum Value {
    Null,
    Bool(bool),
    Number(Number),
    String(String),
    Array(Vec<Node>),
    Object(Map),
}

/// `GripJSONType` values from grip.inc.
pub mod json_type {
    use crate::Cell;
    pub const NULL: Cell = 1;
    pub const STRING: Cell = 2;
    pub const NUMBER: Cell = 3;
    pub const OBJECT: Cell = 4;
    pub const ARRAY: Cell = 5;
    pub const BOOLEAN: Cell = 6;
    /// `GripJSONError`: "any type" when passed to `grip_json_object_has_value`.
    pub const ANY: Cell = 7;
}

/// Deepest nesting the recursive helpers accept, to keep them far away from
/// the end of the server's stack.
const MAX_DEPTH: usize = 1000;

impl Value {
    pub fn type_id(&self) -> Cell {
        match self {
            Value::Null => json_type::NULL,
            Value::String(_) => json_type::STRING,
            Value::Number(_) => json_type::NUMBER,
            Value::Object(_) => json_type::OBJECT,
            Value::Array(_) => json_type::ARRAY,
            Value::Bool(_) => json_type::BOOLEAN,
        }
    }

    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "null",
            Value::String(_) => "a string",
            Value::Number(_) => "a number",
            Value::Object(_) => "an object",
            Value::Array(_) => "an array",
            Value::Bool(_) => "a boolean",
        }
    }

    pub fn as_str(&self) -> NativeResult<&str> {
        match self {
            Value::String(s) => Ok(s),
            v => Err(format!("JSON value is {}, not a string", v.type_name())),
        }
    }

    /// The value as a Pawn integer. Fractions are truncated toward zero, as
    /// AMX Mod X's `json_get_number` does; numbers that do not fit in a cell
    /// are an error instead of being silently wrapped.
    pub fn as_cell(&self) -> NativeResult<Cell> {
        let Value::Number(n) = self else {
            return Err(format!("JSON value is {}, not a number", self.type_name()));
        };
        let out_of_range = || format!("JSON number {n} does not fit in a cell");
        if let Some(i) = n.as_i64() {
            Cell::try_from(i).map_err(|_| out_of_range())
        } else if let Some(f) = n.as_f64() {
            let t = f.trunc();
            if t >= f64::from(Cell::MIN) && t <= f64::from(Cell::MAX) {
                Ok(t as Cell)
            } else {
                Err(out_of_range())
            }
        } else {
            Err(out_of_range())
        }
    }

    pub fn as_float(&self) -> NativeResult<f32> {
        match self {
            Value::Number(n) => n
                .as_f64()
                .map(|f| f as f32)
                .ok_or_else(|| format!("JSON number {n} is not representable as a float")),
            v => Err(format!("JSON value is {}, not a number", v.type_name())),
        }
    }

    pub fn as_bool(&self) -> NativeResult<bool> {
        match self {
            Value::Bool(b) => Ok(*b),
            v => Err(format!("JSON value is {}, not a boolean", v.type_name())),
        }
    }
}

pub fn node(v: Value) -> Node {
    Rc::new(RefCell::new(v))
}

pub fn from_cell(i: Cell) -> Node {
    node(Value::Number(i.into()))
}

/// A Pawn float as JSON. The float is widened through its shortest decimal
/// form, so `0.1` is stored as 0.1 and not as 0.10000000149011612.
/// NaN and infinities have no JSON form and become null.
pub fn from_float(f: f32) -> Node {
    let n = f
        .is_finite()
        .then(|| f.to_string().parse::<f64>().ok())
        .flatten()
        .and_then(Number::from_f64);
    node(n.map_or(Value::Null, Value::Number))
}

pub fn from_serde(v: serde_json::Value) -> Node {
    node(match v {
        serde_json::Value::Null => Value::Null,
        serde_json::Value::Bool(b) => Value::Bool(b),
        serde_json::Value::Number(n) => Value::Number(n),
        serde_json::Value::String(s) => Value::String(s),
        serde_json::Value::Array(a) => Value::Array(a.into_iter().map(from_serde).collect()),
        serde_json::Value::Object(o) => {
            Value::Object(o.into_iter().map(|(k, v)| (k, from_serde(v))).collect())
        }
    })
}

pub fn parse_slice(bytes: &[u8]) -> Result<Node, serde_json::Error> {
    serde_json::from_slice::<serde_json::Value>(bytes).map(from_serde)
}

/// A tree of nodes built on a worker thread, on its way to the main thread.
///
/// Nodes are `Rc`, which is not `Send`: two threads touching clones of one
/// `Rc` would race on its count. A detached tree has no such clones. It is
/// built from scratch by [`parse_detached`], nothing else ever points into it,
/// and the only way to reach its nodes is [`DetachedTree::into_node`], which
/// gives up the whole tree at once. So every reference count in it is only
/// ever touched by one thread at a time: the worker until it is sent, the
/// main thread afterwards.
pub struct DetachedTree(Node);

// SAFETY: see the type's documentation; the tree is moved as a whole and no
// clone of any node in it exists outside it.
unsafe impl Send for DetachedTree {}

impl DetachedTree {
    pub fn into_node(self) -> Node {
        self.0
    }
}

impl std::fmt::Debug for DetachedTree {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DetachedTree")
    }
}

/// Parses into a finished tree on the calling thread, so the thread that
/// receives it has nothing left to do but use it.
pub fn parse_detached(bytes: &[u8]) -> Result<DetachedTree, String> {
    parse_slice(bytes)
        .map(DetachedTree)
        .map_err(|e| e.to_string())
}

/// Converts to a `serde_json::Value`. Nesting deeper than `limit` levels (the
/// root is level 1) is an error rather than being cut off silently.
pub fn to_serde(n: &Node, limit: usize) -> NativeResult<serde_json::Value> {
    fn go(n: &Node, depth: usize, limit: usize) -> NativeResult<serde_json::Value> {
        if depth > limit {
            return Err(format!(
                "JSON value is nested deeper than the recursion limit ({limit})"
            ));
        }
        Ok(match &*n.borrow() {
            Value::Null => serde_json::Value::Null,
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Number(n) => serde_json::Value::Number(n.clone()),
            Value::String(s) => serde_json::Value::String(s.clone()),
            Value::Array(a) => serde_json::Value::Array(
                a.iter()
                    .map(|e| go(e, depth + 1, limit))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(o) => serde_json::Value::Object(
                o.iter()
                    .map(|(k, v)| Ok((k.clone(), go(v, depth + 1, limit)?)))
                    .collect::<NativeResult<_>>()?,
            ),
        })
    }
    if limit == 0 {
        return Err("Recursion limit should be at least 1".to_owned());
    }
    go(n, 1, limit.min(MAX_DEPTH))
}

pub fn serialize(n: &Node, pretty: bool, limit: usize) -> NativeResult<String> {
    let v = to_serde(n, limit)?;
    let s = if pretty {
        serde_json::to_string_pretty(&v)
    } else {
        serde_json::to_string(&v)
    };
    s.map_err(|e| format!("Can't serialize JSON: {e}"))
}

/// A copy that shares no nodes with the original.
pub fn deep_copy(n: &Node) -> NativeResult<Node> {
    fn go(n: &Node, depth: usize) -> NativeResult<Node> {
        if depth > MAX_DEPTH {
            return Err(format!(
                "JSON value is nested deeper than {MAX_DEPTH} levels"
            ));
        }
        Ok(node(match &*n.borrow() {
            Value::Null => Value::Null,
            Value::Bool(b) => Value::Bool(*b),
            Value::Number(x) => Value::Number(x.clone()),
            Value::String(s) => Value::String(s.clone()),
            Value::Array(a) => Value::Array(
                a.iter()
                    .map(|e| go(e, depth + 1))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Object(o) => Value::Object(
                o.iter()
                    .map(|(k, v)| Ok((k.clone(), go(v, depth + 1)?)))
                    .collect::<NativeResult<_>>()?,
            ),
        }))
    }
    go(n, 1)
}

/// Structural equality. Object key order does not matter, and numbers are
/// compared as doubles with the same 1e-6 tolerance AMX Mod X (parson) uses.
pub fn equals(a: &Node, b: &Node) -> bool {
    if Rc::ptr_eq(a, b) {
        return true;
    }
    match (&*a.borrow(), &*b.borrow()) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => match (x.as_i64(), y.as_i64()) {
            (Some(x), Some(y)) => x == y,
            _ => match (x.as_f64(), y.as_f64()) {
                (Some(x), Some(y)) => (x - y).abs() < 0.000_001,
                _ => x == y,
            },
        },
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equals(x, y))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter()
                    .all(|(k, v)| y.get(k).is_some_and(|w| equals(v, w)))
        }
        _ => false,
    }
}

/// True if `needle` is `haystack` or appears anywhere inside it.
pub fn contains(haystack: &Node, needle: &Node) -> bool {
    if Rc::ptr_eq(haystack, needle) {
        return true;
    }
    match &*haystack.borrow() {
        Value::Array(a) => a.iter().any(|e| contains(e, needle)),
        Value::Object(o) => o.values().any(|v| contains(v, needle)),
        _ => false,
    }
}

/// Refuses to put `value` inside `container` if that would make a cycle.
fn check_no_cycle(container: &Node, value: &Node) -> NativeResult<()> {
    if contains(value, container) {
        Err("Can't insert a JSON value into itself or into one of its own children".to_owned())
    } else {
        Ok(())
    }
}

/// Schema validation with the semantics documented in grip.inc (the same as
/// parson's `json_validate`):
/// - null in the schema accepts any value;
/// - otherwise the types must match;
/// - an empty schema object accepts any object; a non-empty one requires each
///   of its keys, recursively validated (extra keys in the value are fine);
/// - an empty schema array accepts any array; otherwise every element of the
///   value must validate against the schema's first element.
pub fn validate(schema: &Node, value: &Node) -> bool {
    let schema = schema.borrow();
    if matches!(*schema, Value::Null) {
        return true;
    }
    let value_ref = value.borrow();
    if schema.type_id() != value_ref.type_id() {
        return false;
    }
    match (&*schema, &*value_ref) {
        (Value::Array(s), Value::Array(v)) => match s.first() {
            None => true,
            Some(template) => v.iter().all(|e| validate(template, e)),
        },
        (Value::Object(s), Value::Object(v)) => s
            .iter()
            .all(|(k, sv)| v.get(k).is_some_and(|vv| validate(sv, vv))),
        _ => true,
    }
}

fn path(name: &str, dot_notation: bool) -> NativeResult<Vec<&str>> {
    if !dot_notation {
        return Ok(vec![name]);
    }
    let parts: Vec<&str> = name.split('.').collect();
    if parts.iter().any(|p| p.is_empty()) {
        return Err(format!("Empty key in dot notation path `{name}`"));
    }
    Ok(parts)
}

fn not_object(name: &str, v: &Value) -> String {
    format!(
        "Can't look up `{name}`: JSON value is {}, not an object",
        v.type_name()
    )
}

/// Looks up a member of an object. `Ok(None)` means the path is well formed
/// but a key along it is missing (or an intermediate value is not an object);
/// `Err` means the starting value is not an object or the path is malformed.
pub fn find_member(obj: &Node, name: &str, dot_notation: bool) -> NativeResult<Option<Node>> {
    let parts = path(name, dot_notation)?;
    if !matches!(*obj.borrow(), Value::Object(_)) {
        return Err(not_object(name, &obj.borrow()));
    }
    let mut current = obj.clone();
    for part in parts {
        let next = match &*current.borrow() {
            Value::Object(o) => o.get(part).cloned(),
            _ => None,
        };
        match next {
            Some(n) => current = n,
            None => return Ok(None),
        }
    }
    Ok(Some(current))
}

pub fn get_member(obj: &Node, name: &str, dot_notation: bool) -> NativeResult<Node> {
    find_member(obj, name, dot_notation)?
        .ok_or_else(|| format!("JSON object has no value at `{name}`"))
}

/// Sets a member of an object, replacing any old value in place (the key keeps
/// its position). With dot notation, missing intermediate objects are created,
/// as AMX Mod X's json.inc does.
pub fn set_member(obj: &Node, name: &str, dot_notation: bool, value: Node) -> NativeResult<()> {
    let parts = path(name, dot_notation)?;
    let (last, parents) = parts
        .split_last()
        .expect("path() never returns an empty list");
    let mut parent = obj.clone();
    for part in parents {
        let next = match &mut *parent.borrow_mut() {
            Value::Object(o) => o
                .entry((*part).to_owned())
                .or_insert_with(|| node(Value::Object(Map::new())))
                .clone(),
            v => return Err(not_object(name, v)),
        };
        parent = next;
    }
    check_no_cycle(&parent, &value)?;
    match &mut *parent.borrow_mut() {
        Value::Object(o) => {
            o.insert((*last).to_owned(), value);
            Ok(())
        }
        v => Err(not_object(name, v)),
    }
}

/// Removes a member. Returns `Ok(false)` if it was not there.
pub fn remove_member(obj: &Node, name: &str, dot_notation: bool) -> NativeResult<bool> {
    let parts = path(name, dot_notation)?;
    let (last, parents) = parts
        .split_last()
        .expect("path() never returns an empty list");
    let parent = if parents.is_empty() {
        obj.clone()
    } else {
        match find_member(obj, &parents.join("."), true)? {
            Some(p) => p,
            None => return Ok(false),
        }
    };
    match &mut *parent.borrow_mut() {
        // shift_remove keeps the order of the remaining keys.
        Value::Object(o) => Ok(o.shift_remove(*last).is_some()),
        v if parents.is_empty() => Err(not_object(name, v)),
        _ => Ok(false),
    }
}

fn index(i: Cell, len: usize) -> NativeResult<usize> {
    usize::try_from(i)
        .ok()
        .filter(|&i| i < len)
        .ok_or_else(|| format!("Index {i} is out of bounds (array has {len} elements)"))
}

fn not_array(v: &Value) -> String {
    format!("JSON value is {}, not an array", v.type_name())
}

pub fn array_len(arr: &Node) -> NativeResult<usize> {
    match &*arr.borrow() {
        Value::Array(a) => Ok(a.len()),
        v => Err(not_array(v)),
    }
}

pub fn array_get(arr: &Node, i: Cell) -> NativeResult<Node> {
    match &*arr.borrow() {
        Value::Array(a) => Ok(a[index(i, a.len())?].clone()),
        v => Err(not_array(v)),
    }
}

pub fn array_replace(arr: &Node, i: Cell, value: Node) -> NativeResult<()> {
    check_no_cycle(arr, &value)?;
    match &mut *arr.borrow_mut() {
        Value::Array(a) => {
            let i = index(i, a.len())?;
            a[i] = value;
            Ok(())
        }
        v => Err(not_array(v)),
    }
}

pub fn array_append(arr: &Node, value: Node) -> NativeResult<()> {
    check_no_cycle(arr, &value)?;
    match &mut *arr.borrow_mut() {
        Value::Array(a) => {
            a.push(value);
            Ok(())
        }
        v => Err(not_array(v)),
    }
}

pub fn array_remove(arr: &Node, i: Cell) -> NativeResult<()> {
    match &mut *arr.borrow_mut() {
        Value::Array(a) => {
            let i = index(i, a.len())?;
            a.remove(i);
            Ok(())
        }
        v => Err(not_array(v)),
    }
}

pub fn object_len(obj: &Node) -> NativeResult<usize> {
    match &*obj.borrow() {
        Value::Object(o) => Ok(o.len()),
        v => Err(format!("JSON value is {}, not an object", v.type_name())),
    }
}

pub fn object_entry_at(obj: &Node, i: Cell) -> NativeResult<(String, Node)> {
    match &*obj.borrow() {
        Value::Object(o) => {
            let (k, v) = o
                .get_index(index(i, o.len())?)
                .expect("index() checked the bounds");
            Ok((k.clone(), v.clone()))
        }
        v => Err(format!("JSON value is {}, not an object", v.type_name())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Node {
        parse_slice(s.as_bytes()).unwrap()
    }

    fn text(n: &Node) -> String {
        serialize(n, false, 100).unwrap()
    }

    #[test]
    fn round_trips_and_keeps_key_order() {
        let n = parse(r#"{"b":1,"a":[true,null,"x",1.5]}"#);
        assert_eq!(text(&n), r#"{"b":1,"a":[true,null,"x",1.5]}"#);
    }

    #[test]
    fn members_share_nodes_with_their_parent() {
        let root = parse(r#"{"inner":{"x":1}}"#);
        let inner = get_member(&root, "inner", false).unwrap();
        set_member(&inner, "y", false, from_cell(2)).unwrap();
        assert_eq!(text(&root), r#"{"inner":{"x":1,"y":2}}"#);
    }

    #[test]
    fn set_replaces_in_place_and_detaches_old_handles() {
        let root = parse(r#"{"a":{"x":1},"b":2}"#);
        let old_a = get_member(&root, "a", false).unwrap();
        set_member(&root, "a", false, from_cell(5)).unwrap();
        assert_eq!(text(&root), r#"{"a":5,"b":2}"#);
        assert_eq!(text(&old_a), r#"{"x":1}"#);
    }

    #[test]
    fn dot_notation_reads_and_creates_intermediate_objects() {
        let root = parse(r#"{"a":{"b":3}}"#);
        assert_eq!(
            get_member(&root, "a.b", true).unwrap().borrow().as_cell(),
            Ok(3)
        );
        assert!(get_member(&root, "a.b", false).is_err());
        assert!(get_member(&root, "a..b", true).is_err());
        set_member(&root, "x.y.z", true, from_cell(1)).unwrap();
        assert_eq!(text(&root), r#"{"a":{"b":3},"x":{"y":{"z":1}}}"#);
        assert!(set_member(&root, "a.b.c", true, from_cell(1)).is_err());
    }

    #[test]
    fn find_member_reports_missing_keys_without_error() {
        // Upstream issue #155: has_value on a missing key must just be false.
        let root = parse("{}");
        assert!(find_member(&root, "someKey", false).unwrap().is_none());
        assert!(find_member(&root, "a.b", true).unwrap().is_none());
        assert!(find_member(&from_cell(1), "a", false).is_err());
    }

    #[test]
    fn remove_member_supports_dot_notation() {
        let root = parse(r#"{"a":{"b":1,"c":2},"d":3}"#);
        assert_eq!(remove_member(&root, "a.b", true), Ok(true));
        assert_eq!(remove_member(&root, "a.zz", true), Ok(false));
        assert_eq!(remove_member(&root, "nope.zz", true), Ok(false));
        assert_eq!(remove_member(&root, "d", false), Ok(true));
        assert_eq!(text(&root), r#"{"a":{"c":2}}"#);
    }

    #[test]
    fn cycles_are_refused() {
        let a = parse("{}");
        let b = parse("[]");
        assert!(set_member(&a, "self", false, a.clone()).is_err());
        array_append(&b, a.clone()).unwrap();
        assert!(set_member(&a, "b", false, b.clone()).is_err());
        assert!(array_append(&b, b.clone()).is_err());
        assert!(array_replace(&b, 0, b.clone()).is_err());
        // Sharing without a cycle is fine.
        let shared = parse("1");
        set_member(&a, "x", false, shared.clone()).unwrap();
        set_member(&a, "y", false, shared).unwrap();
    }

    #[test]
    fn out_of_range_indexes_are_errors_not_panics() {
        let arr = parse("[1]");
        assert!(array_get(&arr, 1).is_err());
        assert!(array_get(&arr, -1).is_err());
        assert!(array_remove(&arr, 5).is_err());
        assert!(array_replace(&arr, 1, from_cell(0)).is_err());
        assert!(object_entry_at(&parse("{}"), 0).is_err());
        array_remove(&arr, 0).unwrap();
        assert_eq!(array_len(&arr), Ok(0));
    }

    #[test]
    fn numbers() {
        assert_eq!(parse("2.9").borrow().as_cell(), Ok(2));
        assert_eq!(parse("-2.9").borrow().as_cell(), Ok(-2));
        assert!(parse("5000000000").borrow().as_cell().is_err());
        assert!(parse("1e300").borrow().as_cell().is_err());
        assert_eq!(parse("7").borrow().as_float(), Ok(7.0));
        assert_eq!(text(&from_float(0.1)), "0.1");
        assert_eq!(text(&from_float(f32::NAN)), "null");
    }

    #[test]
    fn equality_ignores_key_order() {
        assert!(equals(
            &parse(r#"{"a":1,"b":[1,2]}"#),
            &parse(r#"{"b":[1,2],"a":1.0}"#)
        ));
        assert!(!equals(&parse("[1,2]"), &parse("[2,1]")));
        assert!(!equals(&parse("1"), &parse(r#""1""#)));
    }

    #[test]
    fn validate_follows_the_documented_rules() {
        let schema = parse(r#"{"name":"","age":0}"#);
        assert!(validate(&schema, &parse(r#"{"name":"Joe","age":25}"#)));
        assert!(validate(
            &schema,
            &parse(r#"{"name":"Joe","age":25,"gender":"m"}"#)
        ));
        assert!(!validate(&schema, &parse(r#"{"name":"Joe"}"#)));
        assert!(!validate(
            &schema,
            &parse(r#"{"name":"Joe","age":"Cucumber"}"#)
        ));
        assert!(validate(&parse("{}"), &parse(r#"{"x":1}"#)));
        assert!(validate(&parse("[]"), &parse("[1,\"a\"]")));
        assert!(validate(&parse("[0]"), &parse("[1,2]")));
        assert!(!validate(&parse("[0]"), &parse("[1,\"a\"]")));
        assert!(validate(&parse("null"), &parse("\"anything\"")));
        assert!(validate(
            &parse(r#"{"o":{"x":0}}"#),
            &parse(r#"{"o":{"x":1,"y":2}}"#)
        ));
    }

    #[test]
    fn recursion_limit_is_enforced() {
        let n = parse(r#"{"a":{"b":{}}}"#);
        assert!(serialize(&n, false, 3).is_ok());
        assert!(serialize(&n, false, 2).is_err());
        assert!(serialize(&n, false, 0).is_err());
    }

    #[test]
    fn deep_copy_shares_nothing() {
        let a = parse(r#"{"x":{"y":1}}"#);
        let b = deep_copy(&a).unwrap();
        set_member(
            &get_member(&b, "x", false).unwrap(),
            "y",
            false,
            from_cell(2),
        )
        .unwrap();
        assert_eq!(text(&a), r#"{"x":{"y":1}}"#);
        assert_eq!(text(&b), r#"{"x":{"y":2}}"#);
    }

    #[test]
    fn pretty_output() {
        assert_eq!(
            serialize(&parse(r#"{"a":1}"#), true, 10).unwrap(),
            "{\n  \"a\": 1\n}"
        );
    }

    #[test]
    fn detached_tree_moves_to_another_thread() {
        let tree = std::thread::spawn(|| parse_detached(br#"{"a":[1,{"b":true}]}"#).unwrap())
            .join()
            .unwrap();
        let root = tree.into_node();
        let a = get_member(&root, "a", false).unwrap();
        assert_eq!(array_len(&a).unwrap(), 2);
        assert!(parse_detached(b"{oops").is_err());
    }
}
