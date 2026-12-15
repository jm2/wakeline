// SPDX-License-Identifier: GPL-3.0-or-later
//! The heads-up display, in Nodewright's panels: standings top-left, the
//! countdown and round results in the centre, speed, rubber and brake
//! gauges bottom-centre, and frame rate, ping and rollback depth
//! bottom-left.

use bevy::diagnostic::{DiagnosticsStore, FrameTimeDiagnosticsPlugin};
use bevy::prelude::*;
use sim::Phase;

use crate::menu::Screen;
use crate::palette;
use crate::session::{Session, Status};

#[derive(Resource)]
pub struct UiCamera(pub Entity);

#[derive(Component)]
pub struct HudRoot;
#[derive(Component)]
pub struct Standings;
#[derive(Component)]
pub struct Heading;
#[derive(Component)]
pub struct Row(usize);
#[derive(Component)]
pub struct RowSwatch(usize);
#[derive(Component)]
pub struct RowName(usize);
#[derive(Component)]
pub struct RowScore(usize);
#[derive(Component)]
pub struct Banner;
#[derive(Component)]
pub struct SubBanner;
#[derive(Component)]
pub struct Gauges;
#[derive(Component)]
pub struct SpeedText;
#[derive(Component)]
pub struct Bar(Gauge);
#[derive(Component)]
pub struct Stats;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Gauge {
    Speed,
    Rubber,
    Brake,
}

const PANEL: Color = Color::srgba(0.04, 0.06, 0.12, 0.78);
const EDGE: Color = Color::srgba(0.30, 0.38, 0.58, 0.55);
const ROWS: usize = 16;
const BAR_W: f32 = 220.0;

pub const CONTROLS: &str = "Left/Right or A/D turn    Down/Space brake    C camera    Esc menu";

fn font(size: f32) -> TextFont {
    TextFont {
        font_size: FontSize::Px(size),
        ..default()
    }
}

fn panel() -> (BackgroundColor, BorderColor) {
    (BackgroundColor(PANEL), BorderColor::all(EDGE))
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
            HudRoot,
        ))
        .with_children(|root| {
            // Standings.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: px(14),
                    top: px(12),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(3),
                    padding: UiRect::axes(px(12), px(8)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(8)),
                    min_width: px(230),
                    ..default()
                },
                panel(),
                Standings,
            ))
            .with_children(|p| {
                p.spawn((
                    Text::new(""),
                    font(13.0),
                    TextColor(palette::MUTED),
                    Heading,
                ));
                for i in 0..ROWS {
                    p.spawn((
                        Node {
                            column_gap: px(8),
                            align_items: AlignItems::Center,
                            display: Display::None,
                            ..default()
                        },
                        Row(i),
                    ))
                    .with_children(|r| {
                        r.spawn((
                            Node {
                                width: px(10),
                                height: px(10),
                                ..default()
                            },
                            UiTransform::from_rotation(Rot2::degrees(45.0)),
                            BackgroundColor(palette::team(i as u16)),
                            RowSwatch(i),
                        ));
                        r.spawn((
                            Text::new(""),
                            font(15.0),
                            TextColor(palette::TEXT),
                            Node {
                                flex_grow: 1.0,
                                ..default()
                            },
                            RowName(i),
                        ));
                        r.spawn((
                            Text::new(""),
                            font(15.0),
                            TextColor(palette::MUTED),
                            RowScore(i),
                        ));
                    });
                }
            });

            // The centre banner.
            root.spawn(Node {
                position_type: PositionType::Absolute,
                top: percent(24),
                width: percent(100),
                flex_direction: FlexDirection::Column,
                align_items: AlignItems::Center,
                row_gap: px(6),
                ..default()
            })
            .with_children(|c| {
                c.spawn((
                    Text::new(""),
                    font(64.0),
                    TextColor(palette::ICE),
                    TextShadow {
                        offset: Vec2::new(0.0, 3.0),
                        color: Color::srgba(0.2, 0.45, 1.0, 0.55),
                    },
                    TextLayout::justify(Justify::Center),
                    Banner,
                ));
                c.spawn((
                    Text::new(""),
                    font(19.0),
                    TextColor(palette::MUTED),
                    TextLayout::justify(Justify::Center),
                    SubBanner,
                ));
            });

            // Gauges.
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    bottom: px(14),
                    left: percent(50),
                    margin: UiRect::left(px(-190)),
                    width: px(380),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(5),
                    padding: UiRect::axes(px(16), px(10)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(10)),
                    ..default()
                },
                panel(),
                Gauges,
            ))
            .with_children(|g| {
                g.spawn((
                    Text::new(""),
                    font(26.0),
                    TextColor(palette::TEXT),
                    SpeedText,
                ));
                for (gauge, name) in [
                    (Gauge::Speed, "SPEED"),
                    (Gauge::Rubber, "RUBBER"),
                    (Gauge::Brake, "BRAKE"),
                ] {
                    g.spawn(Node {
                        align_items: AlignItems::Center,
                        column_gap: px(10),
                        ..default()
                    })
                    .with_children(|r| {
                        r.spawn((
                            Text::new(name),
                            font(12.0),
                            TextColor(palette::MUTED),
                            Node {
                                width: px(64),
                                ..default()
                            },
                        ));
                        r.spawn((
                            Node {
                                width: px(BAR_W),
                                height: px(6),
                                border_radius: BorderRadius::all(px(3)),
                                ..default()
                            },
                            BackgroundColor(palette::DARKM),
                        ))
                        .with_child((
                            Node {
                                width: px(0),
                                height: percent(100),
                                border_radius: BorderRadius::all(px(3)),
                                ..default()
                            },
                            BackgroundColor(palette::ICE),
                            Bar(gauge),
                        ));
                    });
                }
            });

            // Frame rate, ping and controls.
            root.spawn((
                Text::new(""),
                font(13.0),
                TextColor(palette::MUTED),
                Node {
                    position_type: PositionType::Absolute,
                    left: px(14),
                    bottom: px(12),
                    ..default()
                },
                Stats,
            ));
        });
}

/// The HUD shows in a match, not over the menu's backdrop.
pub fn show(screen: Res<Screen>, mut q: Query<&mut Node, With<HudRoot>>) {
    let want = if *screen == Screen::Game {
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

fn secs(ticks: u32, hz: u32) -> u32 {
    ticks.div_ceil(hz.max(1))
}

/// How others reach a game this machine hosts: from their Join page, or
/// by typing an address (the best two, for machines with several networks).
fn join_hint(reach: &[std::net::SocketAddr]) -> String {
    let typed: Vec<String> = reach
        .iter()
        .take(2)
        .map(|&a| net::discovery::address_text(a))
        .collect();
    if typed.is_empty() {
        "\nOthers join from Join LAN game on this network.".into()
    } else {
        format!(
            "\nOthers join from Join LAN game on this network, or by address: {}",
            typed.join(" or ")
        )
    }
}

/// The round started speeding up in the last two seconds.
fn just_sped_up(w: &sim::World) -> bool {
    let t = w.tuned();
    let raced = w.tick.saturating_sub(w.round_start + t.countdown);
    w.phase == Phase::Race
        && t.speed_ramp > 0
        && raced >= t.ramp_after
        && raced - t.ramp_after < w.rules.tick_hz * 2
}

/// The centre banner: (big line, small line).
pub fn banner(s: &Session) -> (String, String) {
    match &s.status {
        Status::Connecting => return ("".into(), "Connecting...".into()),
        Status::Closed(why) => return ("Disconnected".into(), why.clone()),
        Status::Lobby => {
            let sub = match &s.lobby {
                Some(l) => {
                    let taken = l.seats.iter().filter(|x| x.taken && !x.bot).count();
                    let people = l.seats.iter().filter(|x| !x.bot).count();
                    format!(
                        "Waiting for riders: {taken} of {people} seats taken{}",
                        if s.hosting.is_some() {
                            join_hint(&s.reach)
                        } else {
                            String::new()
                        }
                    )
                }
                None => "Waiting for the host...".into(),
            };
            return ("Lobby".into(), sub);
        }
        Status::Racing => {}
    }
    let Some(w) = s.world() else {
        return (String::new(), String::new());
    };
    let hz = w.rules.tick_hz;
    let name = |p: Option<u16>| p.map_or("Nobody".to_string(), |p| s.name(p).to_string());
    let me = s.you();
    match w.phase {
        Phase::Countdown { until } => {
            let left = until.saturating_sub(w.tick);
            (
                secs(left, hz).max(1).to_string(),
                format!("Round {}", w.round + 1),
            )
        }
        Phase::Race => {
            let t = w.tuned();
            let since = w.tick.saturating_sub(w.round_start + t.countdown);
            if since < hz * 6 / 10 {
                return ("GO".into(), String::new());
            }
            let alive = me.is_none_or(|p| w.cycles[usize::from(p)].alive);
            if alive && just_sped_up(w) {
                return ("SPEED UP".into(), "It only gets faster from here.".into());
            }
            match me.map(|p| &w.cycles[usize::from(p)]) {
                Some(c) if !c.alive && w.players[usize::from(me.unwrap_or(0))].active => {
                    let by = match c.killer {
                        Some(k) if Some(k) != me => format!("{} got you", s.name(k)),
                        Some(_) => "Your own wall".into(),
                        None => "The rim".into(),
                    };
                    (String::new(), format!("{by}. Out until the next round."))
                }
                _ => (String::new(), String::new()),
            }
        }
        Phase::Over { until, winner } => {
            let head = match winner {
                Some(p) if Some(p) == me => "You take the round".to_string(),
                Some(p) => format!("{} takes the round", s.name(p)),
                None => "Nobody survives".to_string(),
            };
            let left = secs(until.saturating_sub(w.tick), hz);
            (head, format!("Next round in {left}"))
        }
        Phase::Done { winner } => {
            let head = match winner {
                Some(p) if Some(p) == me => "You win the match".to_string(),
                w => format!("{} wins the match", name(w)),
            };
            (head, "A new match starts shortly.".into())
        }
    }
}

#[allow(clippy::type_complexity, clippy::too_many_arguments)]
pub fn update(
    s: Res<Session>,
    diags: Res<DiagnosticsStore>,
    mut rows: Query<(&Row, &mut Node), (Without<Gauges>, Without<Bar>)>,
    mut gauges: Query<&mut Node, (With<Gauges>, Without<Row>, Without<Bar>)>,
    mut bars: Query<(&Bar, &mut Node, &mut BackgroundColor), (Without<Row>, Without<Gauges>)>,
    mut swatches: Query<(&RowSwatch, &mut BackgroundColor), Without<Bar>>,
    mut texts: ParamSet<(
        Query<&mut Text, With<Heading>>,
        Query<(&RowName, &mut Text, &mut TextColor)>,
        Query<(&RowScore, &mut Text)>,
        Query<&mut Text, With<Banner>>,
        Query<&mut Text, With<SubBanner>>,
        Query<&mut Text, With<SpeedText>>,
        Query<&mut Text, With<Stats>>,
    )>,
) {
    let world = s.world();
    // Before a match, the panel lists the lobby's seats instead.
    let lobby = s.lobby.as_ref().filter(|_| world.is_none());
    let n = match (world, lobby) {
        (Some(w), _) => w.players.len(),
        (None, Some(l)) => l.seats.len(),
        (None, None) => 0,
    };
    for (r, mut node) in &mut rows {
        let want = if r.0 < n {
            Display::Flex
        } else {
            Display::None
        };
        if node.display != want {
            node.display = want;
        }
    }
    if let Some(w) = world {
        let to = w.rules.rounds_to_win;
        let head = if to > 0 {
            format!("ROUND {}    FIRST TO {to}", w.round + 1)
        } else {
            format!("ROUND {}", w.round + 1)
        };
        if let Ok(mut t) = texts.p0().single_mut()
            && t.0 != head
        {
            t.0 = head;
        }
        for (r, mut t, mut c) in &mut texts.p1() {
            let Some(p) = w.players.get(r.0) else {
                continue;
            };
            let alive = w.cycles[r.0].alive;
            let mut name = s.name(r.0 as u16).to_string();
            if Some(r.0 as u16) == s.you() {
                name.push_str("  (you)");
            }
            if !p.active {
                name.push_str("  left");
            }
            if t.0 != name {
                t.0 = name;
            }
            c.0 = if alive || !matches!(w.phase, Phase::Race) {
                palette::TEXT
            } else {
                palette::MUTED.with_alpha(0.6)
            };
        }
        for (r, mut t) in &mut texts.p2() {
            let Some(p) = w.players.get(r.0) else {
                continue;
            };
            let v = format!("{}   {} kills", p.score, p.kills);
            if t.0 != v {
                t.0 = v;
            }
        }
        for (sw, mut bg) in &mut swatches {
            let lit =
                w.cycles.get(sw.0).is_some_and(|c| c.alive) || !matches!(w.phase, Phase::Race);
            let c = palette::team(sw.0 as u16);
            bg.0 = if lit { c } else { c.with_alpha(0.3) };
        }
    } else if let Some(l) = lobby {
        if let Ok(mut t) = texts.p0().single_mut()
            && t.0 != "LOBBY"
        {
            t.0 = "LOBBY".into();
        }
        for (r, mut t, mut c) in &mut texts.p1() {
            let Some(seat) = l.seats.get(r.0) else {
                continue;
            };
            let name = if seat.taken {
                seat.name.clone()
            } else {
                "open seat".into()
            };
            if t.0 != name {
                t.0 = name;
            }
            c.0 = if seat.taken {
                palette::TEXT
            } else {
                palette::MUTED.with_alpha(0.6)
            };
        }
        for (r, mut t) in &mut texts.p2() {
            let Some(seat) = l.seats.get(r.0) else {
                continue;
            };
            let v = match (seat.bot, seat.taken) {
                (true, _) => "bot",
                (false, true) => "ready",
                (false, false) => "",
            };
            if t.0 != v {
                t.0 = v.into();
            }
        }
        for (sw, mut bg) in &mut swatches {
            let c = palette::team(sw.0 as u16);
            let taken = l.seats.get(sw.0).is_some_and(|x| x.taken);
            bg.0 = if taken { c } else { c.with_alpha(0.3) };
        }
    }
    let (big, small) = banner(&s);
    if let Ok(mut t) = texts.p3().single_mut()
        && t.0 != big
    {
        t.0 = big;
    }
    if let Ok(mut t) = texts.p4().single_mut()
        && t.0 != small
    {
        t.0 = small;
    }

    // Gauges for your rider while it's out there.
    let mine = s
        .you()
        .and_then(|p| Some((world?, world?.cycles.get(usize::from(p))?)))
        .filter(|(w, c)| c.alive && w.players.iter().any(|p| p.active));
    for mut g in &mut gauges {
        let want = if mine.is_some() {
            Display::Flex
        } else {
            Display::None
        };
        if g.display != want {
            g.display = want;
        }
    }
    if let Some((w, c)) = mine {
        let t = w.tuned();
        let unit = sim::UNIT as f32;
        let speed = c.speed as f32 / unit;
        let line = if c.grind > 0 {
            format!("{speed:.1}  GRINDING")
        } else if w
            .players
            .get(usize::from(s.you().unwrap_or(0)))
            .is_some_and(|p| p.braking)
        {
            format!("{speed:.1}  BRAKING")
        } else {
            format!("{speed:.1}")
        };
        if let Ok(mut tx) = texts.p5().single_mut()
            && tx.0 != line
        {
            tx.0 = line;
        }
        for (b, mut node, mut bg) in &mut bars {
            let (f, colour) = match b.0 {
                // How close to flat out (the top rises late in a round).
                Gauge::Speed => (
                    c.speed as f32 / w.top_speed().max(1) as f32,
                    if c.grind > 0 {
                        palette::team(s.you().unwrap_or(0))
                    } else {
                        palette::ICE
                    },
                ),
                Gauge::Rubber => {
                    let f = 1.0 - c.rubber as f32 / t.rubber.max(1) as f32;
                    (
                        f,
                        if f < 0.3 {
                            palette::DANGER
                        } else {
                            palette::ICE
                        },
                    )
                }
                Gauge::Brake => (
                    1.0 - c.brake as f32 / (t.brake_ticks * 1000).max(1) as f32,
                    palette::STEEL,
                ),
            };
            let wpx = px(BAR_W * f.clamp(0.0, 1.0));
            if node.width != wpx {
                node.width = wpx;
            }
            bg.0 = colour;
        }
    }

    let fps = diags
        .get(&FrameTimeDiagnosticsPlugin::FPS)
        .and_then(|d| d.smoothed())
        .unwrap_or(0.0);
    let mut line = format!("{fps:.0} fps");
    if s.hosting.is_none()
        && let Some(rtt) = s.clock.rtt_us()
    {
        line.push_str(&format!("    ping {:.1} ms", rtt as f32 / 1000.0));
    }
    if let Some(f) = s.follower.as_ref() {
        let hz = f.timeline.world().rules.tick_hz.max(1);
        line.push_str(&format!(
            "    rollback {} ms",
            f.timeline.stats.last * 1000 / hz
        ));
        if f.desyncs > 0 {
            line.push_str(&format!("    {} desyncs", f.desyncs));
        }
    }
    line.push('\n');
    line.push_str(CONTROLS);
    if let Ok(mut t) = texts.p6().single_mut()
        && t.0 != line
    {
        t.0 = line;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_speed_up_is_announced_for_two_seconds() {
        let mut w = sim::World::new(sim::Ruleset::default(), 2, 0);
        let mut ev = Vec::new();
        while w.phase != Phase::Race {
            w.step(&mut ev);
        }
        // Only the clock matters: set it to moments either side.
        let go = w.tick;
        let at = |w: &mut sim::World, ms: u32| {
            w.tick = go + ms;
            just_sped_up(w)
        };
        assert!(!at(&mut w, 29_999));
        assert!(at(&mut w, 30_000));
        assert!(at(&mut w, 31_999));
        assert!(!at(&mut w, 32_000));
    }

    #[test]
    fn the_lobby_says_where_to_join() {
        let a = |s: &str| s.parse::<std::net::SocketAddr>().unwrap();
        assert!(join_hint(&[]).ends_with("on this network."));
        let two = join_hint(&[
            a("192.168.1.20:47430"),
            a("10.0.0.7:47430"),
            a("10.1.0.1:47430"),
        ]);
        assert!(
            two.ends_with("by address: 192.168.1.20 or 10.0.0.7"),
            "{two}"
        );
    }
}
