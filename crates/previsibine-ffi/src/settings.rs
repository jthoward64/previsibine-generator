// SPDX-FileCopyrightText: 2026 Tag Howard <tag@jthoward.dev>
// SPDX-License-Identifier: GPL-3.0-or-later

//! The settings there are, as the interface shows them.

use std::sync::OnceLock;

use previsibine::options::{self, Given, Known};

use crate::output::str_of;
use crate::types::*;

const NONE: PvbValue = PvbValue { kind: PVB_VALUE_OFF, of: PvbValueOf { uint: 0 } };

const fn number(uint: u64) -> PvbValue {
    PvbValue { kind: PVB_VALUE_UNSIGNED, of: PvbValueOf { uint } }
}

const fn unsigned(of: options::Setting<usize>) -> PvbSetting {
    let (initial, min) = (number(of.initial as u64), number(0));
    PvbSetting { name: str_of(of.name), kind: PVB_VALUE_UNSIGNED, initial, stable: true, help: str_of(of.help), min, max: NONE }
}

const fn boolean(of: options::Setting<bool>) -> PvbSetting {
    let initial = PvbValue { kind: PVB_VALUE_BOOL, of: PvbValueOf { boolean: of.initial } };
    PvbSetting { name: str_of(of.name), kind: PVB_VALUE_BOOL, initial, stable: true, help: str_of(of.help), min: NONE, max: NONE }
}

// The stable settings, by pointers that a program can link or look up, named as the functions are

#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
pub static pvb_setting_at_once: &PvbSetting = &unsigned(options::AT_ONCE);
#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
pub static pvb_setting_exterior_join_ps4: &PvbSetting = &boolean(options::EXTERIOR_PS4);
#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
pub static pvb_setting_interior_join_ps4: &PvbSetting = &boolean(options::INTERIOR_PS4);
#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
pub static pvb_setting_exterior_tome_eyes: &PvbSetting = &unsigned(options::EXTERIOR_EYES);
#[allow(non_upper_case_globals)]
#[unsafe(no_mangle)]
pub static pvb_setting_interior_tome_eyes: &PvbSetting = &unsigned(options::INTERIOR_EYES);

const STABLE: &[&&PvbSetting] = &[&pvb_setting_at_once, &pvb_setting_exterior_join_ps4, &pvb_setting_interior_join_ps4, &pvb_setting_exterior_tome_eyes, &pvb_setting_interior_tome_eyes];

struct Table {
    all: Vec<&'static PvbSetting>,
    listed: Vec<*const PvbSetting>,
}

// SAFETY: neither vector changes once made, and what they point at is never freed
unsafe impl Send for Table {}
// SAFETY: as above
unsafe impl Sync for Table {}

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let (mut all, mut listed) = (Vec::new(), Vec::new());
        for known in Known::all() {
            // the stable ones have theirs already, where the exported pointers say
            let setting: &'static PvbSetting = match STABLE.iter().find(|s| name_of(s) == known.name) {
                Some(s) => s,
                None => Box::leak(Box::new(made(&known))),
            };
            all.push(setting);
            if !known.hidden {
                listed.push(std::ptr::from_ref(setting));
            }
        }
        Table { all, listed }
    })
}

fn made(known: &Known) -> PvbSetting {
    let initial = match known.initial() {
        Given::Bool(boolean) => PvbValue { kind: PVB_VALUE_BOOL, of: PvbValueOf { boolean } },
        Given::Unsigned(uint) => PvbValue { kind: PVB_VALUE_UNSIGNED, of: PvbValueOf { uint } },
        Given::Float(number) => PvbValue { kind: PVB_VALUE_FLOAT, of: PvbValueOf { number } },
        Given::Off => PvbValue { kind: PVB_VALUE_OFF, of: PvbValueOf { uint: 0 } },
        Given::Text(text) => PvbValue { kind: PVB_VALUE_TEXT, of: PvbValueOf { text: str_of(text.to_owned().leak()) } },
    };
    let kind = if initial.kind == PVB_VALUE_OFF { PVB_VALUE_TEXT } else { initial.kind };
    PvbSetting { name: str_of(known.name.clone().leak()), kind, initial, stable: known.stable, help: str_of(""), min: NONE, max: NONE }
}

/// The name of a setting of this library.
fn name_of(setting: &PvbSetting) -> &str {
    // SAFETY: made from a `str` that is never freed
    unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(setting.name.ptr, setting.name.len)) }
}

/// The settings that are listed, `count` of them.
///
/// # Safety
/// `count` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_settings(count: *mut usize) -> *const *const PvbSetting {
    let listed = &table().listed;
    // SAFETY: the caller's contract
    unsafe { *count = listed.len() };
    listed.as_ptr()
}

/// The setting of that name, listed or not; null when there is none.
///
/// # Safety
/// `name` is valid for its length.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn pvb_setting(name: PvbStr) -> *const PvbSetting {
    // SAFETY: the caller's contract
    let name = unsafe { crate::input::text(name) };
    let found = name.ok().and_then(|name| table().all.iter().find(|s| name_of(s) == name));
    found.map_or(std::ptr::null(), |s| std::ptr::from_ref(*s))
}
