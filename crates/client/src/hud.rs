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
/// The centre banner's box, kept clear of the standings on a phone.
#[derive(Component)]
pub struct BannerBox;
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

/// The gauges' panel, centred at the bottom.
const GAUGES_W: f32 = 380.0;

// Two short lines, so they stay clear of the gauges on a 1280-wide screen.
const CONTROLS: &str = "Left/Right or A/D turn    Down/Space brake\nC camera    Esc menu";
// Narrower still on a phone, where the gauges say how to brake.
const TOUCH_CONTROLS: &str = "Tap a side to turn\nPause or Back: menu";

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
            root.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    top: percent(24),
                    width: percent(100),
                    flex_direction: FlexDirection::Column,
                    align_items: AlignItems::Center,
                    row_gap: px(6),
                    ..default()
                },
                BannerBox,
            ))
            .with_children(|c| {
                c.spawn((
                    Text::new(""),
                    font(if crate::touch_ui() { 48.0 } else { 64.0 }),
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
                    margin: UiRect::left(px(-GAUGES_W / 2.0)),
                    width: px(GAUGES_W),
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
                g.spawn((
                    Text::new("HOLD HERE TO BRAKE"),
                    font(11.0),
                    TextColor(palette::MUTED),
                    Node {
                        display: Display::None,
                        align_self: AlignSelf::Center,
                        ..default()
                    },
                    crate::touch::TouchOnly,
                ));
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

/// On a phone the screen is too narrow for the banner to span it: it
/// centres between the standings and the pause button instead, and wraps
/// there. The standings grow with long names, so it measures them. The
/// frame rate and controls wrap short of the gauges.
#[allow(clippy::type_complexity)]
pub fn fit_phone_hud(
    root: Query<&ComputedNode, With<HudRoot>>,
    standings: Query<&ComputedNode, With<Standings>>,
    mut nodes: ParamSet<(
        Query<&mut Node, With<BannerBox>>,
        Query<&mut Node, With<Stats>>,
    )>,
) {
    if !crate::touch_ui() {
        return;
    }
    let logical = |n: &ComputedNode| n.size() * n.inverse_scale_factor();
    if let Ok(panel) = standings.single() {
        // The panel sits 14 in from the left; the pause button takes 92 at
        // the right.
        let left = (14.0 + logical(panel).x + 12.0).round();
        let want = UiRect::new(px(left), px(96), px(0), px(0));
        for mut node in &mut nodes.p0() {
            if node.padding != want {
                node.padding = want;
            }
        }
    }
    if let Ok(screen) = root.single() {
        // Half the screen, less half the gauges, the margin and a gap.
        let room = (logical(screen).x / 2.0 - GAUGES_W / 2.0 - 14.0 - 10.0).max(120.0);
        let want = px(room.round());
        for mut node in &mut nodes.p1() {
            if node.max_width != want {
                node.max_width = want;
            }
        }
    }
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

/// A mode's name, as menus and the HUD show it.
pub fn mode_name(m: sim::Mode) -> &'static str {
    match m {
        sim::Mode::Standing => "Last one standing",
        sim::Mode::Points => "Points",
        sim::Mode::Deathmatch => "Deathmatch",
    }
}

/// The standings panel's heading: where the match is, and what wins it.
fn heading(w: &sim::World) -> String {
    let round = w.round + 1;
    match w.rules.mode {
        sim::Mode::Standing => match w.rules.rounds_to_win {
            0 => format!("ROUND {round}"),
            to => format!("ROUND {round}    FIRST TO {to}"),
        },
        sim::Mode::Points => match w.rules.rounds {
            0 => format!("ROUND {round}    POINTS"),
            n if round > n => format!("ROUND {round}    TIE-BREAK"),
            n => format!("ROUND {round} OF {n}    POINTS"),
        },
        sim::Mode::Deathmatch => {
            let hz = w.rules.tick_hz.max(1);
            let clock = match w.time_left() {
                None => String::new(),
                Some(0) => "    OVERTIME".into(),
                Some(t) => {
                    let s = t.div_ceil(hz);
                    format!("    {}:{:02} LEFT", s / 60, s % 60)
                }
            };
            let to = match w.rules.kills_to_win {
                0 => String::new(),
                k => format!("    TO {k}"),
            };
            format!("DEATHMATCH{clock}{to}")
        }
    }
}

/// Ticks as seconds to one decimal place.
fn tenths(ticks: u32, hz: u32) -> String {
    let t = ticks * 10 / hz.max(1);
    format!("{}.{}", t / 10, t % 10)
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
    if let Some(r) = &s.retry {
        let secs = net::clock_us().saturating_sub(r.since) / 1_000_000;
        return (
            "Reconnecting".into(),
            format!("Lost the connection to the host {secs} s ago"),
        );
    }
    if s.paused() && matches!(s.status, Status::Lobby | Status::Racing) {
        return (
            "Paused".into(),
            "The host's app is in the background".into(),
        );
    }
    if s.local_net_denied
        && matches!(
            s.status,
            Status::Connecting | Status::Lobby | Status::Closed(_)
        )
    {
        return (
            "Local network blocked".into(),
            "Allow Local network access in Android settings for LAN play".into(),
        );
    }
    match &s.status {
        Status::Connecting => return ("".into(), "Connecting...".into()),
        Status::Closed(why) => return ("Disconnected".into(), why.clone()),
        Status::Lobby => {
            let sub = match &s.lobby {
                Some(l) => {
                    let taken = l.seats.iter().filter(|x| x.taken && !x.bot).count();
                    let people = l.seats.iter().filter(|x| !x.bot).count();
                    let blocked = if s
                        .hosting
                        .as_ref()
                        .is_some_and(net::ServerHandle::discovery_blocked)
                    {
                        if cfg!(target_os = "macos") {
                            "\nLocal network access blocked — enable Wakeline in System Settings > Privacy & Security > Local Network, then quit and reopen."
                        } else {
                            "\nLAN discovery blocked by firewall or permissions — join by address."
                        }
                    } else {
                        ""
                    };
                    format!(
                        "Waiting for riders: {taken} of {people} seats taken{}{blocked}",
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
            let sub = if w.rules.mode.rounds() {
                format!("Round {}", w.round + 1)
            } else {
                mode_name(w.rules.mode).into()
            };
            (secs(left, hz).max(1).to_string(), sub)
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
                    let then = if w.rules.mode.rounds() {
                        "Out until the next round.".to_string()
                    } else {
                        let back = c.died.saturating_add(t.respawn).saturating_sub(w.tick);
                        format!("Back in {}", tenths(back, hz))
                    };
                    (String::new(), format!("{by}. {then}"))
                }
                _ => match w.time_left() {
                    Some(0) => (String::new(), "Overtime: the lead is shared.".into()),
                    Some(left) if left <= hz * 10 => (
                        String::new(),
                        format!("{} seconds left", secs(left, hz).max(1)),
                    ),
                    _ => (String::new(), String::new()),
                },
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
    touch: Res<crate::touch::Held>,
    shot: Option<Res<crate::Shot>>,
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
        let head = heading(w);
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
            } else if let Some(note) = s.rider_note(r.0 as u16) {
                name.push_str("  ");
                name.push_str(note);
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
            let v = match w.rules.mode {
                sim::Mode::Standing => format!("{}   {} kills", p.score, p.kills),
                sim::Mode::Points => format!("{} pts   {} kills", p.score, p.kills),
                sim::Mode::Deathmatch => format!("{} kills   {} out", p.kills, p.deaths),
            };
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
    // A phone gives each figure a line of its own: there's no room
    // beside the gauges for them side by side.
    let sep = if touch.in_use() { "\n" } else { "    " };
    let mut line = format!("{fps:.0} fps");
    if s.hosting.is_none()
        && let Some(rtt) = s.clock.rtt_us()
    {
        line.push_str(&format!("{sep}ping {:.1} ms", rtt as f32 / 1000.0));
    }
    if let Some(f) = s.follower.as_ref() {
        let hz = f.timeline.world().rules.tick_hz.max(1);
        line.push_str(&format!(
            "{sep}rollback {} ms",
            f.timeline.stats.last * 1000 / hz
        ));
        if f.desyncs > 0 {
            line.push_str(&format!("{sep}{} desyncs", f.desyncs));
        }
    }
    line.push('\n');
    // A screenshot leaves the figures out: they'd describe the machine
    // taking it, which may well be drawing without a GPU.
    if shot.is_some() {
        line.clear();
    }
    line.push_str(if touch.in_use() {
        TOUCH_CONTROLS
    } else {
        CONTROLS
    });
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
    fn the_heading_says_what_wins_the_match() {
        let world = |mode| {
            let mut w = sim::World::new(sim::Ruleset::for_mode(mode), 2, 0);
            let mut ev = Vec::new();
            while w.phase != Phase::Race {
                w.step(&mut ev);
            }
            w
        };
        let mut w = world(sim::Mode::Standing);
        assert_eq!(heading(&w), "ROUND 1    FIRST TO 5");
        w = world(sim::Mode::Points);
        assert_eq!(heading(&w), "ROUND 1 OF 8    POINTS");
        w.round = 8;
        assert_eq!(heading(&w), "ROUND 9    TIE-BREAK");
        w = world(sim::Mode::Deathmatch);
        assert_eq!(heading(&w), "DEATHMATCH    5:00 LEFT    TO 20");
        w.tick += 299_001;
        assert_eq!(heading(&w), "DEATHMATCH    0:01 LEFT    TO 20");
        w.tick += 1_000;
        assert_eq!(heading(&w), "DEATHMATCH    OVERTIME    TO 20");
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
