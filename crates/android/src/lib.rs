// SPDX-License-Identifier: GPL-3.0-or-later
//! Wakeline for Android. The system loads this library and calls
//! `android_main` (written by `bevy_main`), which opens the main menu.
//! Build it with scripts/build-android.sh (docs/building.md).

use bevy::prelude::bevy_main;

#[bevy_main]
fn main() {
    client::run(client::Launch::menu());
}
