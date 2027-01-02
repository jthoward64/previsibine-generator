// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! What a run builds with, also by name: the path of a field from [`Options`] down, `exterior.tome.fine.voxel`, and its
//! value as JSON.

use std::io;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::failure::Failure;
use crate::precombine::Join;
use crate::previs::{EYES, Settings};

/// A value of a setting. `Text` is read by the type of the setting: JSON, or a string as it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Given<'a> {
    Bool(bool),
    Unsigned(u64),
    Float(f32),
    Off,
    Text(&'a str),
}

impl From<bool> for Given<'_> {
    fn from(v: bool) -> Self {
        Self::Bool(v)
    }
}

impl From<usize> for Given<'_> {
    fn from(v: usize) -> Self {
        Self::Unsigned(v as u64)
    }
}

/// A setting whose name, type and initial value hosts can count on.
#[derive(Debug, Clone, Copy)]
pub struct Setting<T> {
    pub name: &'static str,
    pub initial: T,
    /// A sentence for a user.
    pub help: &'static str,
}

pub const AT_ONCE: Setting<usize> = Setting { name: "at_once", initial: 0, help: "Most tomes built at once, 0 for half as many as there are threads." };
pub const EXTERIOR_PS4: Setting<bool> = Setting { name: "exterior.join.ps4", initial: false, help: "Also makes the combined meshes of exteriors for the PS4." };
pub const INTERIOR_PS4: Setting<bool> = Setting { name: "interior.join.ps4", initial: false, help: "Also makes the combined meshes of interiors for the PS4." };
pub const EXTERIOR_EYES: Setting<usize> = Setting { name: "exterior.tome.eyes", initial: EYES, help: "Positions from which each exterior tome is checked, 0 for no check and no GPU." };
pub const INTERIOR_EYES: Setting<usize> = Setting { name: "interior.tome.eyes", initial: EYES, help: "Positions from which each interior tome is checked, 0 for no check and no GPU." };

/// One of the settings there are.
#[derive(Debug, Clone)]
pub struct Known {
    pub name: String,
    /// The initial value as [`Options::list`] has it.
    text: String,
    pub stable: bool,
    /// Found by name and not listed: one that changes only what a run says of itself, or a whole group that is on, which is
    /// there to be turned off.
    pub hidden: bool,
}

impl Known {
    /// All of them: those of [`Options::list`] in its order, then the groups.
    pub fn all() -> Vec<Self> {
        let stable = [AT_ONCE.name, EXTERIOR_PS4.name, INTERIOR_PS4.name, EXTERIOR_EYES.name, INTERIOR_EYES.name];
        let options = Options::default();
        let listed = options.list().into_iter().map(|(name, text)| Self { stable: stable.contains(&name.as_str()), hidden: name.contains(".tome.told."), name, text });
        let tree = options.tree();
        let groups = ["exterior.tome.fine", "interior.tome.fine"].map(|name| {
            let text = tree.pointer(&format!("/{}", name.replace('.', "/"))).expect("a group").to_string();
            Self { name: name.to_owned(), text, stable: false, hidden: true }
        });
        listed.chain(groups).collect()
    }

    /// What it is where it is not set. One that is off has [`Given::Off`], and takes [`Given::Text`].
    pub fn initial(&self) -> Given<'_> {
        match serde_json::from_str::<Value>(&self.text) {
            Ok(Value::Bool(v)) => Given::Bool(v),
            Ok(Value::Number(n)) => n.as_u64().map_or_else(|| Given::Float(self.text.parse().expect("a number")), Given::Unsigned),
            Ok(Value::Null) => Given::Off,
            _ => Given::Text(&self.text),
        }
    }
}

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
            at_once: AT_ONCE.initial,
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
        let bad = |why: String| Failure::Input.error(why);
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

    /// Sets one by name to a typed value, which has to be of the setting's type.
    pub fn set_value(&mut self, name: &str, value: Given) -> io::Result<()> {
        let text = match value {
            Given::Bool(v) => v.to_string(),
            // a float would take it
            Given::Unsigned(v) => {
                let pointer = format!("/{}", name.replace('.', "/"));
                if [self.tree(), Self::default().tree()].iter().any(|t| t.pointer(&pointer).is_some_and(Value::is_f64)) {
                    return Err(Failure::Input.error(format!("option {name} = {v}: expected a float")));
                }
                v.to_string()
            }
            // with a point or an exponent, which no integer takes
            Given::Float(v) => format!("{v:?}"),
            Given::Off => "null".to_owned(),
            Given::Text(v) => return self.set(name, v),
        };
        self.set(name, &text)
    }

    /// Sets a stable one.
    pub fn set_stable<T: Into<Given<'static>>>(&mut self, setting: Setting<T>, value: T) -> io::Result<()> {
        self.set_value(setting.name, value.into())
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
    fn typed_values_are_of_the_type_of_the_setting() {
        let mut o = Options::default();
        o.set_value("exterior.tome.fine.voxel", Given::Float(32.0)).unwrap();
        o.set_value("exterior.tome.merge_gap", Given::Off).unwrap();
        o.set_value("exterior.tome.merge_gap", Given::Unsigned(3)).unwrap();
        o.set_value("exterior.tome.small", Given::Text("[1, 2, 3]")).unwrap();
        assert_eq!((o.exterior.tome.fine.unwrap().voxel, o.exterior.tome.merge_gap), (32.0, Some(3)));
        let before = format!("{o:?}");
        for (name, value) in [
            ("exterior.tome.fine.voxel", Given::Unsigned(32)),
            ("exterior.tome.fine.voxel", Given::Float(f32::NAN)),
            ("exterior.tome.fine.voxel", Given::Bool(true)),
            ("at_once", Given::Float(4.0)),
            ("exterior.join.small", Given::Unsigned(1)),
        ] {
            assert!(o.set_value(name, value).is_err(), "{name} = {value:?}");
        }
        assert_eq!(format!("{o:?}"), before);
    }

    #[test]
    fn stable_settings_are_there_with_their_types() {
        let known = Known::all();
        let stable = |name: &str, initial: Given| assert!(known.iter().any(|k| k.name == name && k.stable && k.initial() == initial), "{name}");
        stable(AT_ONCE.name, AT_ONCE.initial.into());
        stable(EXTERIOR_PS4.name, EXTERIOR_PS4.initial.into());
        stable(INTERIOR_PS4.name, INTERIOR_PS4.initial.into());
        stable(EXTERIOR_EYES.name, EXTERIOR_EYES.initial.into());
        stable(INTERIOR_EYES.name, INTERIOR_EYES.initial.into());
        assert_eq!(known.iter().filter(|k| k.stable).count(), 5);
        assert!(known.iter().any(|k| k.hidden) && known.iter().all(|k| k.hidden == (k.name.contains(".told.") || k.name.ends_with(".tome.fine"))));
        let mut o = Options::default();
        o.set_stable(EXTERIOR_PS4, true).unwrap();
        assert!(o.exterior.join.ps4 && !o.interior.join.ps4);
        for k in &known {
            o.set_value(&k.name, k.initial()).unwrap();
        }
        assert_eq!(format!("{o:?}"), format!("{:?}", Options::default()));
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
