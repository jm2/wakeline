// SPDX-License-Identifier: GPL-3.0-or-later
//! Riding controls. Every key press counts, even two in one frame (they come
//! from the keyboard messages, not from "pressed this frame"), and each is
//! applied the moment it's read, before the world moves on.
//!
//! Keyboard: Left/A and Right/D turn, Down/S/Space/Shift brake, C camera.
//! Mouse: left and right buttons turn. Gamepad: D-pad or bumpers turn,
//! triggers or A brake, Y camera. Touch: see touch.rs.

use bevy::input::ButtonState;
use bevy::input::keyboard::KeyboardInput;
use bevy::input::mouse::MouseButtonInput;
use bevy::prelude::*;
use sim::{Input, Turn};

use crate::session::Session;
use crate::settings::Settings;
use crate::touch;

const LEFT: [KeyCode; 3] = [KeyCode::ArrowLeft, KeyCode::KeyA, KeyCode::KeyJ];
const RIGHT: [KeyCode; 3] = [KeyCode::ArrowRight, KeyCode::KeyD, KeyCode::KeyL];
const BRAKE: [KeyCode; 5] = [
    KeyCode::ArrowDown,
    KeyCode::KeyS,
    KeyCode::KeyK,
    KeyCode::Space,
    KeyCode::ShiftLeft,
];

/// Read this frame's presses and apply them at once.
pub fn ride(
    mut s: ResMut<Session>,
    mut settings: ResMut<Settings>,
    mut keys_in: MessageReader<KeyboardInput>,
    mut mouse_in: MessageReader<MouseButtonInput>,
    keys: Res<ButtonInput<KeyCode>>,
    gamepads: Query<&Gamepad>,
    mut touches: touch::Controls,
) {
    let mut turns = Vec::new();
    let mut camera = false;
    let no_mod = !crate::has_non_shift_modifier(&keys);
    for k in keys_in.read() {
        if !no_mod || k.state != ButtonState::Pressed || k.repeat {
            continue;
        }
        if LEFT.contains(&k.key_code) {
            turns.push(Turn::Left);
        } else if RIGHT.contains(&k.key_code) {
            turns.push(Turn::Right);
        } else if k.key_code == KeyCode::KeyC {
            camera = true;
        }
    }
    for m in mouse_in.read() {
        if m.state != ButtonState::Pressed {
            continue;
        }
        match m.button {
            MouseButton::Left => turns.push(Turn::Left),
            MouseButton::Right => turns.push(Turn::Right),
            _ => {}
        }
    }
    let touch_brake = touches.read(&mut turns);
    let pad = |b: GamepadButton| gamepads.iter().any(|g| g.just_pressed(b));
    let held = |b: GamepadButton| gamepads.iter().any(|g| g.pressed(b));
    if pad(GamepadButton::DPadLeft) || pad(GamepadButton::LeftTrigger) {
        turns.push(Turn::Left);
    }
    if pad(GamepadButton::DPadRight) || pad(GamepadButton::RightTrigger) {
        turns.push(Turn::Right);
    }
    if pad(GamepadButton::North) {
        camera = true;
    }
    let brake = (no_mod && (keys.any_pressed(BRAKE) || keys.pressed(KeyCode::ShiftRight)))
        || held(GamepadButton::LeftTrigger2)
        || held(GamepadButton::RightTrigger2)
        || held(GamepadButton::South)
        || held(GamepadButton::DPadDown)
        || touch_brake;
    for t in turns {
        s.input(Input::Turn(t));
    }
    s.input(Input::Brake(brake));
    if camera {
        settings.camera = settings.camera.next();
        settings.save();
    }
}

/// Drop presses made while a menu was open, so closing it doesn't replay them.
pub fn drain(
    mut keys_in: MessageReader<KeyboardInput>,
    mut mouse_in: MessageReader<MouseButtonInput>,
    mut touches: touch::Controls,
) {
    keys_in.clear();
    mouse_in.clear();
    touches.drain();
}
