// SPDX-License-Identifier: GPL-3.0-or-later
//! Touch controls, for phones, tablets and touch screens: tap the left or
//! right half of the screen to turn that way, hold the speed gauges to
//! brake, and the pause button (or Back) opens the match menu.
//!
//! A turn counts the moment the finger lands, not when it lifts, so a tap
//! is as quick as a key. Several fingers each count.

use bevy::ecs::system::SystemParam;
use bevy::input::touch::{TouchInput, TouchPhase};
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy::ui_widgets::{Activate, Button, observe};
use bevy::window::PrimaryWindow;
use sim::Turn;

use crate::hud::{Gauges, UiCamera};
use crate::menu::{Menu, Page, Screen};
use crate::palette;

/// Room around the gauges that still brakes (logical px before UI scale):
/// a thumb needn't land exactly on them.
const BRAKE_MARGIN: f32 = 28.0;

/// Fingers holding the brake, and whether a touch has been seen (touch
/// screens on desktops get the touch controls once they're used).
#[derive(Resource, Default)]
pub struct Held {
    brakes: Vec<u64>,
    seen: bool,
}

impl Held {
    /// Show the touch controls: with the touch layout (always on Android),
    /// elsewhere once a finger has touched the screen.
    pub fn in_use(&self) -> bool {
        crate::touch_ui() || self.seen
    }
}

#[derive(Component)]
pub struct TouchRoot;
/// Shown only while the touch controls are.
#[derive(Component)]
pub struct TouchOnly;
#[derive(Component)]
pub struct PauseButton;

/// What a finger landing at a point does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Zone {
    Left,
    Right,
    Brake,
    /// A button, which handles the touch itself.
    Button,
}

/// Which zone a point is in. `brake` and `button` say whether it's over
/// those; anything else turns by which half of the screen it's in.
pub fn zone(x: f32, width: f32, brake: bool, button: bool) -> Zone {
    if button {
        Zone::Button
    } else if brake {
        Zone::Brake
    } else if x < width / 2.0 {
        Zone::Left
    } else {
        Zone::Right
    }
}

/// Touches this frame, and the screen areas they're sorted by.
#[derive(SystemParam)]
pub struct Controls<'w, 's> {
    input: MessageReader<'w, 's, TouchInput>,
    held: ResMut<'w, Held>,
    windows: Query<'w, 's, &'static Window, With<PrimaryWindow>>,
    gauges: Query<'w, 's, (&'static ComputedNode, &'static UiGlobalTransform), With<Gauges>>,
    buttons: Query<'w, 's, (&'static ComputedNode, &'static UiGlobalTransform), With<PauseButton>>,
    scale: Res<'w, UiScale>,
}

impl Controls<'_, '_> {
    /// Adds this frame's touch turns to `turns`; true while a finger holds
    /// the brake.
    pub fn read(&mut self, turns: &mut Vec<Turn>) -> bool {
        let (width, sf) = self
            .windows
            .single()
            .map_or((0.0, 1.0), |w| (w.width(), w.scale_factor()));
        let events: Vec<TouchInput> = self.input.read().cloned().collect();
        for t in events {
            self.held.seen = true;
            match t.phase {
                TouchPhase::Started => {
                    // UI positions are physical pixels.
                    let p = t.position * sf;
                    let margin = Vec2::splat(BRAKE_MARGIN * sf * self.scale.0);
                    let brake = self.gauges.iter().any(|(n, g)| inside(n, g, p, margin));
                    let button = self
                        .buttons
                        .iter()
                        .any(|(n, g)| inside(n, g, p, Vec2::ZERO));
                    match zone(t.position.x, width, brake, button) {
                        Zone::Left => turns.push(Turn::Left),
                        Zone::Right => turns.push(Turn::Right),
                        Zone::Brake => self.held.brakes.push(t.id),
                        Zone::Button => {}
                    }
                }
                TouchPhase::Ended | TouchPhase::Canceled => {
                    self.held.brakes.retain(|&id| id != t.id);
                }
                TouchPhase::Moved => {}
            }
        }
        !self.held.brakes.is_empty()
    }

    /// Drop touches made while a menu was open, and let go of the brake.
    pub fn drain(&mut self) {
        if self.input.read().next().is_some() {
            self.held.seen = true;
        }
        self.input.clear();
        self.held.brakes.clear();
    }
}

/// Is physical point `p` within `margin` of the node?
fn inside(n: &ComputedNode, g: &UiGlobalTransform, p: Vec2, margin: Vec2) -> bool {
    let Some(inv) = g.try_inverse() else {
        return false;
    };
    let local = inv.transform_point2(p);
    let half = n.size() / 2.0 + margin;
    n.size().cmpgt(Vec2::ZERO).all() && local.abs().cmple(half).all()
}

pub fn setup(mut commands: Commands, cam: Res<UiCamera>) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                left: px(0),
                top: px(0),
                right: px(0),
                bottom: px(0),
                display: Display::None,
                ..default()
            },
            UiTargetCamera(cam.0),
            Pickable::IGNORE,
            TouchRoot,
        ))
        .with_children(|root| {
            // Pause, top right: two bars.
            root.spawn((
                Button,
                observe(|_: On<Activate>, mut menu: ResMut<Menu>| {
                    if menu.page.is_none() {
                        menu.open(Page::Paused);
                    }
                }),
                Node {
                    position_type: PositionType::Absolute,
                    right: px(14),
                    top: px(12),
                    width: px(64),
                    height: px(64),
                    justify_content: JustifyContent::Center,
                    align_items: AlignItems::Center,
                    column_gap: px(10),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(10)),
                    ..default()
                },
                BackgroundColor(palette::BG.with_alpha(0.7)),
                BorderColor::all(Color::srgba(0.30, 0.38, 0.58, 0.55)),
                PauseButton,
            ))
            .with_children(|b| {
                for _ in 0..2 {
                    b.spawn((
                        Node {
                            width: px(7),
                            height: px(24),
                            border_radius: BorderRadius::all(px(2)),
                            ..default()
                        },
                        BackgroundColor(palette::TEXT),
                        Pickable::IGNORE,
                    ));
                }
            });
        });
}

type Shown = Or<(With<TouchRoot>, With<TouchOnly>)>;

/// The touch controls show in a match, once touch is in use.
pub fn show(screen: Res<Screen>, held: Res<Held>, mut q: Query<&mut Node, Shown>) {
    let want = if *screen == Screen::Game && held.in_use() {
        Display::Flex
    } else {
        Display::None
    };
    for mut n in &mut q {
        if n.display != want {
            n.display = want;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_turn_and_the_gauges_brake() {
        assert_eq!(zone(10.0, 900.0, false, false), Zone::Left);
        assert_eq!(zone(449.0, 900.0, false, false), Zone::Left);
        assert_eq!(zone(451.0, 900.0, false, false), Zone::Right);
        assert_eq!(zone(451.0, 900.0, true, false), Zone::Brake);
        // A button over the brake area wins: it handles its own tap.
        assert_eq!(zone(451.0, 900.0, true, true), Zone::Button);
    }
}
