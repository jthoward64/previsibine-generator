// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a run builds with, also by name: the path of a field from [`Options`] down, `exterior.tome.fine.voxel`, and its
//! value as JSON.

use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::precombine::Join;
use crate::previs::Settings;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Options {
    pub exterior: Place,
    pub interior: Place,
    /// Most tomes built at once, 0 for half as many as there are threads. Fewer are while memory is short.
    pub at_once: usize,
}

/// What cells of one kind are built with.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub tome: Settings,
    pub join: Join,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            exterior: Place { tome: Settings::exterior(), join: Join::exterior() },
            interior: Place { tome: Settings::interior(), join: Join::interior() },
            at_once: 0,
        }
    }
}

impl Options {
    /// Every name with its value. A group that is off is one name with the value `null`.
    pub fn list(&self) -> Vec<(String, String)> {
        fn walk(name: String, v: &Value, out: &mut Vec<(String, String)>) {
            match v {
                Value::Object(m) => m.iter().for_each(|(k, v)| walk(if name.is_empty() { k.clone() } else { format!("{name}.{k}") }, v, out)),
                _ => out.push((name, v.to_string())),
            }
        }
        let mut out = Vec::new();
        walk(String::new(), &self.tree(), &mut out);
        out
    }

    /// Sets one by name. `value` is JSON, or a string as it is; `null` turns off what can be off, and a whole object turns
    /// such a group on.
    pub fn set(&mut self, name: &str, value: &str) -> io::Result<()> {
        let bad = |why: String| io::Error::new(io::ErrorKind::InvalidInput, why);
        let given: Value = serde_json::from_str(value).unwrap_or_else(|_| value.into());
        let mut tree = self.tree();
        let mut at = &mut tree;
        for (i, _) in name.match_indices('.').chain([(name.len(), "")]) {
            let key = name[..i].rsplit('.').next().unwrap_or_default();
            if at.is_null() {
                return Err(bad(format!("option {name}: {} is off; set it whole, as a JSON object", &name[..i - key.len() - 1])));
            }
            at = at.get_mut(key).ok_or_else(|| bad(format!("no option {name}")))?;
        }
        *at = given.clone();
        let set: Self = serde_json::from_value(tree).map_err(|e| bad(format!("option {name} = {value}: {e}")))?;
        // a number past an f32's range reads as infinite, which is written as null
        let pointer = format!("/{}", name.replace('.', "/"));
        if !given.is_null() && set.tree().pointer(&pointer).is_none_or(Value::is_null) {
            return Err(bad(format!("option {name} = {value}: out of range")));
        }
        for (what, p) in [("exterior", &set.exterior.tome), ("interior", &set.interior.tome)] {
            let fine = p.fine.iter().flat_map(|f| [("fine.voxel", f.voxel), ("fine.tile", f.tile)]);
            if let Some((k, v)) = fine.chain([("voxel", p.voxel), ("tile", p.tile)]).find(|(_, v)| *v <= 0.0) {
                return Err(bad(format!("option {name} = {value}: {what}.tome.{k} is {v}, not over 0")));
            }
        }
        *self = set;
        Ok(())
    }

    fn tree(&self) -> Value {
        // by way of text, which has an f32 in its own digits and not in those of the f64 it becomes
        let text = serde_json::to_string(self).expect("settings are plain data");
        serde_json::from_str(&text).expect("JSON just written")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_come_back_as_they_were() {
        let mut o = Options::default();
        let before = format!("{o:?}");
        for (name, value) in o.list() {
            o.set(&name, &value).unwrap();
        }
        assert_eq!(format!("{o:?}"), before);
        assert!(o.list().contains(&("exterior.tome.small".into(), "[102.4,8192.0,256.0]".into())));
    }

    #[test]
    fn options_are_set_by_name() {
        let mut o = Options::default();
        o.set("exterior.tome.fine.voxel", "32").unwrap();
        o.set("interior.join.side", "2048.5").unwrap();
        o.set("interior.tome.fine", "null").unwrap();
        o.set("exterior.tome.detail", r#"{"paths": "setdressing", "large": 64, "tall": 128, "join": false}"#).unwrap();
        o.set("exterior.tome.detail.paths", "furniture").unwrap();
        assert_eq!(o.exterior.tome.fine.unwrap().voxel, 32.0);
        assert_eq!((o.interior.join.side, o.exterior.join.side), (2048.5, 9999.0));
        assert!(o.interior.tome.fine.is_none());
        assert_eq!(o.exterior.tome.detail.unwrap().paths, "furniture");
    }

    #[test]
    fn bad_options_change_nothing() {
        let mut o = Options::default();
        let before = format!("{o:?}");
        for (name, value, why) in [
            ("exterior.tome.fine.voxels", "16", "no option"),
            ("voxel", "16", "no option"),
            ("", "16", "no option"),
            ("exterior.tome.fine.voxel.x", "16", "no option"),
            ("exterior.tome.meld.views", "16", "exterior.tome.meld is off"),
            ("exterior.tome.meld", r#"{"views": 16}"#, "missing field"),
            ("exterior.tome.fine.voxel", "wide", "expected f32"),
            ("exterior.tome.fine.voxel", "1e39", "out of range"),
            ("exterior.tome.fine.voxel", "0", "not over 0"),
            ("exterior.tome.fine.voxel", "null", "expected f32"),
            ("exterior.tome.fine.cap", "1.5", "expected usize"),
            ("exterior.join.small", "1", "expected a boolean"),
        ] {
            let e = o.set(name, value).unwrap_err().to_string();
            assert!(e.contains(why), "{name} = {value}: {e}");
        }
        assert_eq!(format!("{o:?}"), before);
    }
}
