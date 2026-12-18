// SPDX-License-Identifier: GPL-3.0-or-later
//! The main menu and the in-match menu, laid out as Nodewright's: a column
//! on the left over a live arena (a bots-only match seen from a slow
//! orbit), a small-caps tagline, the big ice-blue title, a lit diamond and a
//! fading line, and rows with diamond marks.
//!
//! Every page is a list of items. Mouse, keyboard and gamepad all move the
//! same focus: Up/Down (D-pad, left stick) choose, Left/Right change a
//! setting, Enter (A) selects, Esc (B) goes back.

use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::picking::hover::Hovered;
use bevy::prelude::*;
use bevy::ui_widgets::{Activate, Button, observe};

use crate::hud::UiCamera;
use crate::palette;
use crate::scene::{self, OnArena, SceneState};
use crate::session::{self, Mode, Options, Session, Status};
use crate::settings::{
    self, ARENAS, KILLS, MINUTES, NAME_MAX, POINTS_ROUNDS, Pacing, ROUNDS, Settings, TRAILS,
};
use sim::Mode as Game;

/// Which screen the app is on.
#[derive(Resource, Clone, Copy, PartialEq, Eq, Debug)]
pub enum Screen {
    Menu,
    Game,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Main,
    Race,
    Host,
    Join,
    Settings,
    /// Over a match: resume, leave or quit.
    Paused,
    /// The connection closed.
    Result,
}

impl Page {
    pub fn parse(s: &str) -> Option<Page> {
        Some(match s {
            "main" => Page::Main,
            "race" => Page::Race,
            "host" => Page::Host,
            "join" => Page::Join,
            "settings" => Page::Settings,
            "paused" => Page::Paused,
            "result" => Page::Result,
            _ => return None,
        })
    }
    pub fn overlay(self) -> bool {
        matches!(self, Page::Paused | Page::Result)
    }
    fn heading(self) -> &'static str {
        match self {
            Page::Main => "",
            Page::Race => "Quick race",
            Page::Host => "Host a LAN game",
            Page::Join => "Join a LAN game",
            Page::Settings => "Settings",
            Page::Paused => "Match menu",
            Page::Result => "Disconnected",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Item {
    Race,
    Host,
    Join,
    Settings,
    Quit,
    Bots,
    Level,
    Arena,
    GameMode,
    Rounds,
    PointsRounds,
    Minutes,
    Kills,
    Trail,
    Humans,
    HostBots,
    Name,
    Volume,
    Camera,
    Bloom,
    Shadows,
    Pacing,
    Fullscreen,
    Pipelined,
    Address,
    JoinAddress,
    Found(usize),
    StartRace,
    StartHost,
    Back,
    Resume,
    MainMenu,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Action,
    Stepper,
    Toggle,
    Field,
}

impl Item {
    fn kind(self) -> Kind {
        use Item::*;
        match self {
            Bots | Level | Arena | GameMode | Rounds | PointsRounds | Minutes | Kills | Trail
            | Humans | HostBots | Volume | Camera | Pacing => Kind::Stepper,
            Bloom | Shadows | Fullscreen | Pipelined => Kind::Toggle,
            Name | Address => Kind::Field,
            _ => Kind::Action,
        }
    }
}

/// Starts a new session on the next frame, clearing the old arena.
#[derive(Resource, Default)]
pub struct Switch(pub Option<(Options, Screen)>);

#[derive(Resource)]
pub struct Menu {
    pub page: Option<Page>,
    focus: usize,
    items: Vec<Item>,
    /// What the panel shows, to know when to rebuild it.
    drawn: Option<(Option<Page>, Vec<Item>)>,
    /// A text field is taking keystrokes.
    editing: bool,
    /// Clicks and key presses to act on: (item, -1/+1 step, or 0 = select).
    queue: Vec<(Item, i32)>,
    browser: Option<net::discovery::Browser>,
    found: Vec<net::discovery::Found>,
    /// A problem to show under the items (bad address, no discovery).
    note: Option<String>,
    /// This machine's LAN addresses, looked up when the Host page opens.
    lan: Vec<std::net::IpAddr>,
    stick_wait: f32,
    backdrop_since: f64,
    closed_since: Option<f64>,
}

impl Menu {
    pub fn new(page: Option<Page>) -> Menu {
        let mut m = Menu {
            page: None,
            focus: 0,
            items: Vec::new(),
            drawn: None,
            editing: false,
            queue: Vec::new(),
            browser: None,
            found: Vec::new(),
            note: None,
            lan: Vec::new(),
            stick_wait: 0.0,
            backdrop_since: 0.0,
            closed_since: None,
        };
        if let Some(p) = page {
            m.open(p);
        }
        m
    }

    /// The row with the focus.
    pub fn focus(&self) -> usize {
        self.focus
    }

    /// A text field is taking keystrokes.
    pub fn editing(&self) -> bool {
        self.editing
    }

    /// The Join page is looking for games on the LAN.
    pub fn browsing(&self) -> bool {
        self.browser.is_some()
    }

    pub fn open(&mut self, page: Page) {
        self.page = Some(page);
        self.focus = 0;
        self.editing = false;
        self.note = None;
        if page == Page::Host {
            self.lan = net::discovery::lan_addrs();
        }
        if page == Page::Join {
            if self.browser.is_none() {
                match net::discovery::Browser::new() {
                    Ok(b) => self.browser = Some(b),
                    Err(e) => self.note = Some(format!("LAN discovery isn't available: {e}")),
                }
            }
        } else {
            self.browser = None;
            self.found.clear();
        }
    }

    fn close(&mut self) {
        self.page = None;
        self.editing = false;
        self.browser = None;
        self.found.clear();
    }

    /// Back to the main menu, with the item that led away in focus.
    fn back(&mut self) {
        let from = match self.page {
            Some(Page::Race) => Item::Race,
            Some(Page::Host) => Item::Host,
            Some(Page::Join) => Item::Join,
            Some(Page::Settings) => Item::Settings,
            Some(Page::Paused) => return self.close(),
            _ => return,
        };
        self.open(Page::Main);
        self.items = items(Page::Main, self, Game::Standing);
        self.focus = self.items.iter().position(|&i| i == from).unwrap_or(0);
    }
}

/// The rows that set up a match in `game`: the mode, its targets, and
/// the trail.
fn match_rows(game: Game) -> Vec<Item> {
    use Item::*;
    let targets: &[Item] = match game {
        Game::Standing => &[Rounds],
        Game::Points => &[PointsRounds],
        Game::Deathmatch => &[Minutes, Kills],
    };
    [GameMode]
        .into_iter()
        .chain(targets.iter().copied())
        .chain([Trail])
        .collect()
}

fn items(page: Page, m: &Menu, game: Game) -> Vec<Item> {
    use Item::*;
    match page {
        Page::Main => vec![Race, Host, Join, Settings, Quit],
        Page::Race => [Bots, Level, Arena]
            .into_iter()
            .chain(match_rows(game))
            .chain([StartRace, Back])
            .collect(),
        Page::Host => [Humans, HostBots, Level, Arena]
            .into_iter()
            .chain(match_rows(game))
            .chain([StartHost, Back])
            .collect(),
        Page::Join => (0..m.found.len())
            .map(Found)
            .chain([Address, JoinAddress, Back])
            .collect(),
        // Phones are always full screen.
        Page::Settings if TOUCH => vec![
            Name, Volume, Camera, Bloom, Shadows, Pacing, Pipelined, Back,
        ],
        Page::Settings => vec![
            Name, Volume, Camera, Bloom, Shadows, Pacing, Fullscreen, Pipelined, Back,
        ],
        Page::Paused => vec![Resume, Camera, MainMenu, Quit],
        Page::Result => vec![MainMenu, Quit],
    }
}

fn label(item: Item, m: &Menu) -> String {
    use Item::*;
    match item {
        Race => "Quick race".into(),
        Host => "Host LAN game".into(),
        Join => "Join LAN game".into(),
        Settings => "Settings".into(),
        Quit => "Quit".into(),
        Bots => "Bots".into(),
        Level => "Bot skill".into(),
        Arena => "Arena".into(),
        GameMode => "Mode".into(),
        Rounds => "Rounds to win".into(),
        PointsRounds => "Rounds".into(),
        Minutes => "Time limit".into(),
        Kills => "Kills to win".into(),
        Trail => "Trail".into(),
        Humans => "Players".into(),
        HostBots => "Bots".into(),
        Name => "Your name".into(),
        Volume => "Sound".into(),
        Camera => "Camera".into(),
        Bloom => "Glow".into(),
        Shadows => "Shadows".into(),
        Pacing => "Frame pacing".into(),
        Fullscreen => "Fullscreen".into(),
        Pipelined => "Render pipelining".into(),
        Address => "Address".into(),
        JoinAddress => "Join this address".into(),
        Found(i) => m
            .found
            .get(i)
            .map_or_else(|| "...".into(), |g| g.info.name.clone()),
        StartRace => "Start".into(),
        StartHost => "Start hosting".into(),
        Back => "Back".into(),
        Resume => "Resume".into(),
        MainMenu if m.page == Some(Page::Paused) => "Leave match".into(),
        MainMenu => "Main menu".into(),
    }
}

// Touch screens get their own wording for the controls.
const TOUCH: bool = cfg!(target_os = "android");
const KEYS_HINT: &str = if TOUCH {
    "Tap to choose    < > change    Back: back"
} else {
    "Up/Down choose    Left/Right change    Enter select    Esc back"
};
const DONE_TYPING: &str = if TOUCH { "tap it again" } else { "press Enter" };

fn rounds_text(r: u16) -> String {
    if r == 0 {
        "Endless".into()
    } else {
        r.to_string()
    }
}

fn trail_text(cells: u32) -> String {
    if cells == 0 {
        "Whole".into()
    } else {
        format!("{cells} cells")
    }
}

/// What a match from these settings will be, for the Start rows.
fn match_text(s: &Settings) -> String {
    match s.game {
        Game::Standing if s.rounds == 0 => "rounds without end".into(),
        Game::Standing => format!("first to {} round wins", s.rounds),
        Game::Points if s.points_rounds == 0 => "rounds for points, without end".into(),
        Game::Points => format!("{} rounds for points", s.points_rounds),
        Game::Deathmatch => match (s.minutes, s.kills) {
            (0, 0) => "a deathmatch without end".into(),
            (0, k) => format!("a deathmatch to {k} kills"),
            (m, 0) => format!("a {m}-minute deathmatch"),
            (m, k) => format!("a {m}-minute deathmatch, or first to {k} kills"),
        },
    }
}

/// The value at the right of a row; `editing` for the field being typed in.
fn value(item: Item, s: &Settings, m: &Menu, editing: bool, blink: bool) -> Option<String> {
    let on = |b: bool| if b { "On" } else { "Off" }.to_string();
    let caret = if editing && blink { "_" } else { " " };
    Some(match item {
        Item::Bots => s.bots.to_string(),
        Item::Level => s.level.name().into(),
        Item::Arena => format!("{0} x {0}", s.arena),
        Item::GameMode => crate::hud::mode_name(s.game).into(),
        Item::Rounds => rounds_text(s.rounds),
        Item::PointsRounds => rounds_text(s.points_rounds),
        Item::Minutes if s.minutes == 0 => "None".into(),
        Item::Minutes => format!("{} min", s.minutes),
        Item::Kills if s.kills == 0 => "None".into(),
        Item::Kills => s.kills.to_string(),
        Item::Trail => trail_text(s.trail),
        Item::Humans => s.humans.to_string(),
        Item::HostBots => s.host_bots.to_string(),
        Item::Volume if s.volume == 0 => "Off".into(),
        Item::Volume => format!("{} / 10", s.volume),
        Item::Camera => s.camera.name().into(),
        Item::Bloom => on(s.bloom),
        Item::Shadows => on(s.shadows),
        Item::Pacing => s.pacing.name().into(),
        Item::Fullscreen => on(s.fullscreen),
        Item::Pipelined => on(s.pipelined),
        Item::Name => format!("{}{caret}", s.name),
        Item::Address if s.address.is_empty() && !editing => "host or host:port".into(),
        Item::Address => format!("{}{caret}", s.address),
        Item::Found(i) => {
            let g = m.found.get(i)?;
            let seats = format!("{} of {} seats free", g.info.free, g.info.seats);
            match Game::from_key(&g.info.ruleset) {
                Some(game) => format!("{}, {seats}", crate::hud::mode_name(game)),
                None => seats,
            }
        }
        _ => return None,
    })
}

fn help(item: Item, s: &Settings, m: &Menu, session: &Session) -> String {
    use Item::*;
    match item {
        Race => "Race bots on this computer.".into(),
        Host => "Open a game on your local network. Friends join from their Join LAN game screen; bots fill the seats you choose.".into(),
        Join => "Find games on your local network, or join one by address.".into(),
        Settings => "Your name, the camera, and how frames reach the screen.".into(),
        Quit => "Close Wakeline.".into(),
        Bots => "How many bots you race.".into(),
        Level => match s.level {
            ai::Level::Easy => "Slow to react and keeps well clear of walls.",
            ai::Level::Normal => "Quick enough to grind walls for speed.",
            ai::Level::Hard => "Reacts in a blink and cuts it fine.",
        }
        .into(),
        Arena => "The arena for up to four riders. It grows with more, so everyone keeps about the same room.".into(),
        GameMode => match s.game {
            Game::Standing => "Rounds. The last rider standing takes the round; enough round wins take the match.".into(),
            Game::Points => {
                let r = sim::Ruleset::default();
                format!(
                    "Rounds for points: {} for every rider you outlive, {} for every kill. The most points after the last round wins.",
                    r.points_outlive, r.points_kill
                )
            }
            Game::Deathmatch => {
                let r = sim::Ruleset::for_mode(Game::Deathmatch);
                format!(
                    "No rounds: crash and you ride again {} seconds later. Every kill scores; the most kills wins.",
                    r.respawn_ms / 1000
                )
            }
        },
        Rounds => "Round wins needed to take the match. Endless never stops.".into(),
        PointsRounds => "Rounds in the match. A tie for the lead plays another. Endless never stops.".into(),
        Minutes => "How long the deathmatch lasts. A tie for the lead plays on until it's broken.".into(),
        Kills => "Kills that win the match before time runs out.".into(),
        Trail => "How much of each trail stands. Shorter trails fall away behind riders and leave more open floor. Whole keeps every wall until its rider is out.".into(),
        Humans => "Seats for people, yours included. The match starts when they're all taken.".into(),
        HostBots => "Extra seats ridden by bots.".into(),
        Name if m.editing => format!("Type your name, then {DONE_TYPING}."),
        Name => format!(
            "Shown to the other riders. {} it to change it.",
            if TOUCH { "Tap" } else { "Select" }
        ),
        Volume => "How loud the game's sounds are.".into(),
        Camera if TOUCH => "Chase rides low behind you, High chase sees more of the field, Overhead looks straight down.".into(),
        Camera => "Chase rides low behind you, High chase sees more of the field, Overhead looks straight down. C changes it while you ride.".into(),
        Bloom => "The glow around walls and lights. Turn it off for speed.".into(),
        Shadows => "Shadows from the key light. Turn them off for speed on older hardware.".into(),
        Pacing => match s.pacing {
            crate::settings::Pacing::Uncapped => "Every frame shows the moment it's done: the lowest latency, with some tearing.",
            crate::settings::Pacing::Smooth => "Draws as fast as it can and shows the newest frame at each refresh: low latency without tearing.",
            crate::settings::Pacing::Vsync => "One frame per refresh. Smooth and power-saving, with the most latency.",
        }
        .into(),
        Fullscreen => "Borderless fullscreen on the current display. Alt+Enter switches it at any time.".into(),
        Pipelined => "Draws one frame while working out the next: more frames per second, one frame more latency. Takes effect when Wakeline next starts.".into(),
        Address if m.editing => format!("Type the host's address, then {DONE_TYPING}."),
        Address => format!(
            "The host's address, like 192.168.1.20. Port {} is assumed if you leave it out.",
            net::DEFAULT_PORT
        ),
        JoinAddress => "Connect to the address above.".into(),
        Found(i) => m.found.get(i).map_or_else(String::new, |g| {
            let at = g.addrs.first().map_or_else(String::new, |a| format!(" at {a}"));
            format!("Join this game{at}.")
        }),
        StartRace => format!(
            "{} {} bots, {}.",
            s.bots,
            s.level.name().to_lowercase(),
            match_text(s)
        ),
        StartHost => format!(
            "Open the lobby: {} players and {} bots, {}. Others pick it from Join LAN game{}.",
            s.humans,
            s.host_bots,
            match_text(s),
            match m.lan.first() {
                Some(ip) => format!(", or type {ip}"),
                None => String::new(),
            }
        ),
        Back => "Back to the main menu.".into(),
        Resume => "Back to the match.".into(),
        MainMenu if session.hosting.is_some() && m.page == Some(Page::Paused) => {
            "Leave this match. You're the host, so it ends for everyone.".into()
        }
        MainMenu if m.page == Some(Page::Paused) => "Leave this match.".into(),
        MainMenu => match &session.status {
            Status::Closed(why) => why.clone(),
            _ => String::new(),
        },
    }
}

// ---------- drawing ----------

#[derive(Component)]
pub struct MenuRoot;
#[derive(Component)]
pub struct MenuRow(usize);
#[derive(Component)]
pub struct RowMark(usize);
#[derive(Component)]
pub struct RowLabel(usize);
#[derive(Component)]
pub struct RowValue(usize);
#[derive(Component)]
pub struct HelpText;
#[derive(Component)]
pub struct NoteText;

const ACCENT: Color = palette::ICE;
const SHADE: Color = Color::srgba(0.039, 0.059, 0.118, 0.94);
const PANEL: Color = Color::srgba(0.04, 0.06, 0.12, 0.9);
const EDGE: Color = Color::srgba(0.30, 0.38, 0.58, 0.55);

fn font(size: f32) -> TextFont {
    TextFont {
        font_size: FontSize::Px(size),
        ..default()
    }
}

pub fn setup(mut commands: Commands, cam: Res<UiCamera>) {
    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            top: px(0),
            right: px(0),
            bottom: px(0),
            ..default()
        },
        UiTargetCamera(cam.0),
        GlobalZIndex(10),
        Pickable::IGNORE,
        MenuRoot,
    ));
}

/// Rebuild the panel when the page or its items change.
pub fn build(
    mut commands: Commands,
    mut menu: ResMut<Menu>,
    settings: Res<Settings>,
    root: Query<Entity, With<MenuRoot>>,
) {
    let want = menu
        .page
        .map(|p| items(p, &menu, settings.game))
        .unwrap_or_default();
    let key = (menu.page, want.clone());
    if menu.drawn.as_ref() == Some(&key) {
        return;
    }
    let was = menu.items.get(menu.focus).copied();
    menu.items = want;
    menu.focus = was
        .and_then(|w| menu.items.iter().position(|&i| i == w))
        .unwrap_or(menu.focus)
        .min(menu.items.len().saturating_sub(1));
    menu.drawn = Some(key);
    let Ok(root) = root.single() else { return };
    commands.entity(root).despawn_children();
    let Some(page) = menu.page else { return };

    // Long pages (a match's setup) pack their rows closer, to fit a
    // small window.
    let compact = menu.items.len() > 8;
    let rows = |p: &mut ChildSpawnerCommands| {
        for (i, &item) in menu.items.iter().enumerate() {
            spawn_row(p, i, item, compact);
        }
    };
    if page.overlay() {
        commands.entity(root).with_children(|r| {
            r.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    width: percent(100),
                    height: percent(100),
                    ..default()
                },
                BackgroundColor(palette::BG.with_alpha(0.55)),
            ));
            r.spawn((
                Node {
                    position_type: PositionType::Absolute,
                    left: percent(50),
                    top: percent(24),
                    margin: UiRect::left(px(-250)),
                    width: px(500),
                    padding: UiRect::all(px(28)),
                    border: UiRect::all(px(1)),
                    border_radius: BorderRadius::all(px(12)),
                    flex_direction: FlexDirection::Column,
                    row_gap: px(4),
                    ..default()
                },
                BackgroundColor(PANEL),
                BorderColor::all(EDGE),
                Hovered::default(),
            ))
            .with_children(|p| {
                p.spawn((
                    Text::new(page.heading()),
                    font(28.0),
                    TextColor(palette::TEXT),
                    Node {
                        margin: UiRect::bottom(px(14)),
                        ..default()
                    },
                ));
                rows(p);
                help_texts(p);
            });
        });
        return;
    }

    commands.entity(root).with_children(|r| {
        // A shade over the left of the arena so the menu reads.
        r.spawn((
            Node {
                position_type: PositionType::Absolute,
                width: percent(64),
                height: percent(100),
                ..default()
            },
            BackgroundGradient::from(LinearGradient::to_right(vec![
                ColorStop::percent(SHADE, 0.0),
                ColorStop::percent(SHADE.with_alpha(0.82), 50.0),
                ColorStop::percent(SHADE.with_alpha(0.0), 100.0),
            ])),
            Pickable::IGNORE,
        ));
        r.spawn((
            Node {
                position_type: PositionType::Absolute,
                left: percent(7),
                height: percent(100),
                width: px(500),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                // Centred above the footer.
                padding: UiRect::bottom(px(40)),
                ..default()
            },
            Pickable::IGNORE,
        ))
        .with_children(|c| {
            c.spawn((
                Text::new("OPEN-SOURCE ARENA RACING"),
                font(13.0),
                TextColor(ACCENT.with_alpha(0.65)),
            ));
            c.spawn((
                Text::new("WAKELINE"),
                font(if page == Page::Main { 72.0 } else { 48.0 }),
                TextColor(ACCENT),
                TextShadow {
                    offset: Vec2::new(0.0, 3.0),
                    color: Color::srgba(0.2, 0.45, 1.0, 0.55),
                },
            ));
            // A lit diamond and a line trailing from it: a rider and its wall.
            c.spawn(Node {
                align_items: AlignItems::Center,
                margin: UiRect::vertical(px(8)),
                ..default()
            })
            .with_children(|w| {
                w.spawn((
                    Node {
                        width: px(380),
                        height: px(2),
                        ..default()
                    },
                    BackgroundGradient::from(LinearGradient::to_right(vec![
                        ColorStop::percent(ACCENT.with_alpha(0.0), 0.0),
                        ColorStop::percent(ACCENT.with_alpha(0.9), 100.0),
                    ])),
                ));
                w.spawn((
                    Node {
                        width: px(11),
                        height: px(11),
                        ..default()
                    },
                    UiTransform::from_rotation(Rot2::degrees(45.0)),
                    BackgroundColor(ACCENT),
                ));
            });
            if page == Page::Main {
                c.spawn((
                    Text::new("Draw the line. Make them cross it."),
                    font(18.0),
                    TextColor(palette::MUTED),
                    Node {
                        margin: UiRect::bottom(px(30)),
                        ..default()
                    },
                ));
            } else {
                c.spawn((
                    Text::new(page.heading()),
                    font(24.0),
                    TextColor(palette::TEXT),
                    Node {
                        margin: UiRect::new(px(0), px(0), px(14), px(18)),
                        ..default()
                    },
                ));
            }
            c.spawn((
                Node {
                    flex_direction: FlexDirection::Column,
                    row_gap: px(if compact { 2 } else { 4 }),
                    ..default()
                },
                Hovered::default(),
            ))
            .with_children(rows);
            help_texts(c);
        });
        r.spawn((
            Node {
                position_type: PositionType::Absolute,
                bottom: px(0),
                width: percent(100),
                height: px(64),
                ..default()
            },
            BackgroundGradient::from(LinearGradient::to_top(vec![
                ColorStop::percent(SHADE.with_alpha(0.85), 0.0),
                ColorStop::percent(SHADE.with_alpha(0.0), 100.0),
            ])),
            Pickable::IGNORE,
        ));
        r.spawn((
            Text::new(format!(
                "v{}    Free software: GPL 3.0 or later",
                env!("CARGO_PKG_VERSION")
            )),
            font(12.0),
            TextColor(palette::MUTED),
            Node {
                position_type: PositionType::Absolute,
                left: percent(7),
                bottom: px(16),
                ..default()
            },
        ));
        r.spawn((
            Text::new(KEYS_HINT),
            font(12.0),
            TextColor(palette::MUTED),
            Node {
                position_type: PositionType::Absolute,
                right: px(24),
                bottom: px(16),
                ..default()
            },
        ));
    });
}

fn help_texts(p: &mut ChildSpawnerCommands) {
    p.spawn((
        Text::new(""),
        font(15.0),
        TextColor(palette::MUTED),
        Node {
            margin: UiRect::top(px(18)),
            min_height: px(44),
            max_width: px(460),
            ..default()
        },
        HelpText,
    ));
    p.spawn((
        Text::new(""),
        font(15.0),
        TextColor(Color::srgb(1.0, 0.72, 0.55)),
        NoteText,
    ));
}

fn spawn_row(p: &mut ChildSpawnerCommands, i: usize, item: Item, compact: bool) {
    let kind = item.kind();
    let act =
        move |d: i32| observe(move |_: On<Activate>, mut m: ResMut<Menu>| m.queue.push((item, d)));
    p.spawn((
        Node {
            width: px(460),
            height: px(if compact { 36 } else { 42 }),
            align_items: AlignItems::Center,
            padding: UiRect::horizontal(px(12)),
            column_gap: px(14),
            border_radius: BorderRadius::all(px(6)),
            ..default()
        },
        BackgroundGradient::default(),
        Hovered::default(),
        MenuRow(i),
    ))
    .with_children(|r| {
        r.spawn((
            Node {
                width: px(10),
                height: px(10),
                border: UiRect::all(px(2)),
                ..default()
            },
            UiTransform::from_rotation(Rot2::degrees(45.0)),
            BorderColor::all(palette::MUTED),
            BackgroundColor(Color::NONE),
            RowMark(i),
        ));
        r.spawn((
            Button,
            act(0),
            Node {
                flex_grow: 1.0,
                height: percent(100),
                align_items: AlignItems::Center,
                ..default()
            },
        ))
        .with_child((
            Text::new(""),
            font(21.0),
            TextColor(palette::TEXT),
            RowLabel(i),
        ));
        let value = (
            Text::new(""),
            font(19.0),
            TextColor(palette::MUTED),
            RowValue(i),
        );
        match kind {
            Kind::Stepper => {
                // Bigger targets for fingers.
                let arrow = |d: i32| {
                    (
                        Button,
                        act(d),
                        Node {
                            width: px(if TOUCH { 48 } else { 26 }),
                            height: percent(100),
                            justify_content: JustifyContent::Center,
                            align_items: AlignItems::Center,
                            ..default()
                        },
                    )
                };
                r.spawn(arrow(-1)).with_child((
                    Text::new("<"),
                    font(19.0),
                    TextColor(palette::MUTED),
                ));
                r.spawn(value);
                r.spawn(arrow(1)).with_child((
                    Text::new(">"),
                    font(19.0),
                    TextColor(palette::MUTED),
                ));
            }
            Kind::Toggle | Kind::Field => {
                r.spawn((Button, act(0), Node::default())).with_child(value);
            }
            Kind::Action => {
                if matches!(item, Item::Found(_)) {
                    r.spawn(value);
                }
            }
        }
    });
}

/// Texts and focus highlight, every frame.
#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub fn refresh(
    mut menu: ResMut<Menu>,
    settings: Res<Settings>,
    session: Res<Session>,
    time: Res<Time>,
    motion: Res<bevy::input::mouse::AccumulatedMouseMotion>,
    rows: Query<(&MenuRow, &Hovered)>,
    mut row_bg: Query<(&MenuRow, &mut BackgroundGradient)>,
    mut marks: Query<(&RowMark, &mut BorderColor, &mut BackgroundColor), Without<MenuRow>>,
    mut texts: ParamSet<(
        Query<(&RowLabel, &mut Text, &mut TextColor)>,
        Query<(&RowValue, &mut Text, &mut TextColor)>,
        Query<&mut Text, With<HelpText>>,
        Query<&mut Text, With<NoteText>>,
    )>,
) {
    if menu.page.is_none() {
        return;
    }
    // A moving mouse takes the focus to the row under it; a still one
    // doesn't, so a page opening under the cursor keeps its first item.
    let over = rows.iter().find(|(_, h)| h.get()).map(|(r, _)| r.0);
    if motion.delta != Vec2::ZERO
        && !menu.editing
        && let Some(i) = over
    {
        menu.focus = i;
    }
    let focus = menu.focus;
    let blink = time.elapsed_secs().fract() < 0.55;
    for (r, mut bg) in &mut row_bg {
        let lit = !bg.0.is_empty();
        if (r.0 == focus) != lit {
            // The focused row is lit like a fresh wall, fading to the right.
            bg.0 = if r.0 == focus {
                vec![
                    LinearGradient::to_right(vec![
                        ColorStop::percent(ACCENT.with_alpha(0.22), 0.0),
                        ColorStop::percent(ACCENT.with_alpha(0.06), 70.0),
                        ColorStop::percent(ACCENT.with_alpha(0.0), 100.0),
                    ])
                    .into(),
                ]
            } else {
                Vec::new()
            };
        }
    }
    for (m, mut border, mut bg) in &mut marks {
        let on = m.0 == focus;
        *border = BorderColor::all(if on { ACCENT } else { palette::MUTED });
        bg.0 = if on { ACCENT } else { Color::NONE };
    }
    for (l, mut t, mut c) in &mut texts.p0() {
        if let Some(&item) = menu.items.get(l.0) {
            let s = label(item, &menu);
            if t.0 != s {
                t.0 = s;
            }
        }
        c.0 = if l.0 == focus {
            Color::WHITE
        } else {
            palette::TEXT.with_alpha(0.8)
        };
    }
    for (v, mut t, mut c) in &mut texts.p1() {
        if let Some(&item) = menu.items.get(v.0) {
            let editing = menu.editing && v.0 == focus;
            let s = value(item, &settings, &menu, editing, blink).unwrap_or_default();
            if t.0 != s {
                t.0 = s;
            }
        }
        c.0 = if v.0 == focus { ACCENT } else { palette::MUTED };
    }
    let help_line = menu
        .items
        .get(focus)
        .map(|&i| help(i, &settings, &menu, &session))
        .unwrap_or_default();
    if let Ok(mut t) = texts.p2().single_mut()
        && t.0 != help_line
    {
        t.0 = help_line;
    }
    let note = menu.note.clone().unwrap_or_default();
    if let Ok(mut t) = texts.p3().single_mut()
        && t.0 != note
    {
        t.0 = note;
    }
}

// ---------- input and actions ----------

/// Keyboard and gamepad navigation, text entry, and opening the match menu.
#[allow(clippy::too_many_arguments)]
pub fn navigate(
    mut menu: ResMut<Menu>,
    mut settings: ResMut<Settings>,
    screen: Res<Screen>,
    keys: Res<ButtonInput<KeyCode>>,
    mut typed: MessageReader<KeyboardInput>,
    gamepads: Query<&Gamepad>,
    time: Res<Time>,
) {
    let typed: Vec<KeyboardInput> = typed.read().cloned().collect();
    let pad = |b: GamepadButton| gamepads.iter().any(|g| g.just_pressed(b));
    let Some(page) = menu.page else {
        if *screen == Screen::Game
            && (keys.just_pressed(KeyCode::Escape) || pad(GamepadButton::Start))
        {
            menu.open(Page::Paused);
        }
        return;
    };

    // Alt+Enter switches fullscreen (lib.rs), so it neither selects nor
    // finishes typing.
    let alt = keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]);
    if menu.editing {
        let field = menu.items.get(menu.focus).copied();
        let mut done = pad(GamepadButton::South) || pad(GamepadButton::East);
        for k in typed.iter().filter(|k| k.state.is_pressed()) {
            let text = match field {
                Some(Item::Name) => &mut settings.name,
                Some(Item::Address) => &mut settings.address,
                _ => {
                    done = true;
                    break;
                }
            };
            match &k.logical_key {
                Key::Enter if alt => {}
                Key::Enter | Key::Escape | Key::Tab => done = true,
                Key::Backspace => {
                    text.pop();
                }
                _ => {
                    let name = field == Some(Item::Name);
                    let max = if name { NAME_MAX } else { 64 };
                    for c in k.text.iter().flat_map(|t| t.chars()) {
                        let ok = if name {
                            !c.is_control()
                        } else {
                            c.is_ascii_alphanumeric() || ".:-[]%".contains(c)
                        };
                        if ok && text.chars().count() < max {
                            text.push(c);
                        }
                    }
                }
            }
        }
        if done {
            finish_editing(&mut menu, &mut settings);
        }
        return;
    }

    // Left stick, with a repeat delay.
    let stick = gamepads
        .iter()
        .map(|g| {
            Vec2::new(
                g.get(GamepadAxis::LeftStickX).unwrap_or(0.0),
                g.get(GamepadAxis::LeftStickY).unwrap_or(0.0),
            )
        })
        .find(|v| v.length() > 0.5);
    let mut stick_dir = None;
    match stick {
        Some(v) => {
            menu.stick_wait -= time.delta_secs();
            if menu.stick_wait <= 0.0 {
                menu.stick_wait = 0.22;
                stick_dir = Some(if v.y.abs() > v.x.abs() {
                    IVec2::new(0, v.y.signum() as i32)
                } else {
                    IVec2::new(v.x.signum() as i32, 0)
                });
            }
        }
        None => menu.stick_wait = 0.0,
    }
    let key = |codes: &[KeyCode]| codes.iter().any(|&c| keys.just_pressed(c));
    let shift = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let up = key(&[KeyCode::ArrowUp, KeyCode::KeyW])
        || (key(&[KeyCode::Tab]) && shift)
        || pad(GamepadButton::DPadUp)
        || stick_dir == Some(IVec2::Y);
    let down = key(&[KeyCode::ArrowDown, KeyCode::KeyS])
        || (key(&[KeyCode::Tab]) && !shift)
        || pad(GamepadButton::DPadDown)
        || stick_dir == Some(IVec2::NEG_Y);
    let left = key(&[KeyCode::ArrowLeft, KeyCode::KeyA])
        || pad(GamepadButton::DPadLeft)
        || stick_dir == Some(IVec2::NEG_X);
    let right = key(&[KeyCode::ArrowRight, KeyCode::KeyD])
        || pad(GamepadButton::DPadRight)
        || stick_dir == Some(IVec2::X);
    let ok = (!alt && key(&[KeyCode::Enter, KeyCode::NumpadEnter]))
        || key(&[KeyCode::Space])
        || pad(GamepadButton::South);
    let back = key(&[KeyCode::Escape]) || pad(GamepadButton::East);

    let n = menu.items.len().max(1);
    if up {
        menu.focus = (menu.focus + n - 1) % n;
    }
    if down {
        menu.focus = (menu.focus + 1) % n;
    }
    if let Some(&item) = menu.items.get(menu.focus) {
        let steps = matches!(item.kind(), Kind::Stepper | Kind::Toggle);
        if steps && left {
            menu.queue.push((item, -1));
        }
        if steps && right {
            menu.queue.push((item, 1));
        }
        if ok {
            menu.queue.push((item, 0));
        }
    }
    if back && page != Page::Result {
        menu.back();
    }
}

fn step(v: usize, d: i32, lo: usize, hi: usize) -> usize {
    match d {
        0 => {
            if v >= hi {
                lo
            } else {
                v + 1
            }
        }
        d => (v as i64 + i64::from(d)).clamp(lo as i64, hi as i64) as usize,
    }
}

/// Step through a list of choices (select wraps round).
fn cycle<T: Copy + PartialEq>(all: &[T], v: T, d: i32) -> T {
    let i = all.iter().position(|&x| x == v).unwrap_or(0);
    all[step(i, d, 0, all.len() - 1)]
}

/// Leaves a text field, keeping what was typed.
fn finish_editing(menu: &mut Menu, settings: &mut Settings) {
    menu.editing = false;
    let trimmed = settings.name.trim().to_string();
    if trimmed.is_empty() {
        settings.name = Settings::default().name;
    } else if trimmed != settings.name {
        settings.name = trimmed;
    }
    settings.save();
}

/// Act on queued selections.
pub fn act(
    mut menu: ResMut<Menu>,
    mut settings: ResMut<Settings>,
    mut switch: ResMut<Switch>,
    mut exit: MessageWriter<AppExit>,
) {
    let queue = std::mem::take(&mut menu.queue);
    if queue.is_empty() {
        return;
    }
    let before = settings.clone();
    for (item, d) in queue {
        if menu.editing {
            let field = menu.items.get(menu.focus).copied();
            finish_editing(&mut menu, &mut settings);
            if field == Some(item) {
                continue;
            }
        }
        if let Some(i) = menu.items.iter().position(|&x| x == item) {
            menu.focus = i;
        }
        let s = &mut *settings;
        match item {
            Item::Race => menu.open(Page::Race),
            Item::Host => menu.open(Page::Host),
            Item::Join => menu.open(Page::Join),
            Item::Settings => menu.open(Page::Settings),
            Item::Quit => {
                exit.write(AppExit::Success);
            }
            Item::Bots => s.bots = step(s.bots, d, 1, 15),
            Item::Humans => s.humans = step(s.humans, d, 1, 16),
            Item::HostBots => s.host_bots = step(s.host_bots, d, 0, 15),
            Item::Level => s.level = cycle(&ai::Level::ALL, s.level, d),
            Item::Arena => s.arena = cycle(&ARENAS, s.arena, d),
            Item::GameMode => {
                s.game = cycle(&Game::ALL, s.game, d);
                s.trail = settings::usual_trail(s.game);
            }
            Item::Rounds => s.rounds = cycle(&ROUNDS, s.rounds, d),
            Item::PointsRounds => s.points_rounds = cycle(&POINTS_ROUNDS, s.points_rounds, d),
            Item::Minutes => s.minutes = cycle(&MINUTES, s.minutes, d),
            Item::Kills => s.kills = cycle(&KILLS, s.kills, d),
            Item::Trail => s.trail = cycle(&TRAILS, s.trail, d),
            Item::Volume => s.volume = step(usize::from(s.volume), d, 0, 10) as u8,
            Item::Camera => s.camera = cycle(&crate::settings::CamMode::ALL, s.camera, d),
            Item::Pacing => s.pacing = cycle(&Pacing::ALL, s.pacing, d),
            Item::Bloom => s.bloom = !s.bloom,
            Item::Shadows => s.shadows = !s.shadows,
            Item::Fullscreen => s.fullscreen = !s.fullscreen,
            Item::Pipelined => s.pipelined = !s.pipelined,
            Item::Name | Item::Address => menu.editing = true,
            Item::StartRace => {
                let opts = Options {
                    mode: Mode::Solo { bots: s.bots },
                    ..options(s)
                };
                start(&mut menu, &mut switch, opts);
            }
            Item::StartHost => {
                let opts = Options {
                    mode: Mode::Host {
                        humans: s.humans,
                        bots: s.host_bots,
                        port: net::DEFAULT_PORT,
                    },
                    ..options(s)
                };
                start(&mut menu, &mut switch, opts);
            }
            Item::JoinAddress => match parse_addr(&s.address) {
                Some(addr) => {
                    let opts = Options {
                        mode: Mode::Join { addr, pin: None },
                        ..options(s)
                    };
                    start(&mut menu, &mut switch, opts);
                }
                None => {
                    menu.note = Some(format!(
                        "\"{}\" isn't an address. Try 192.168.1.20 or 192.168.1.20:{}.",
                        s.address,
                        net::DEFAULT_PORT
                    ))
                }
            },
            Item::Found(i) => {
                let target = menu.found.get(i).and_then(|g| {
                    Some(Mode::Join {
                        addr: *g.addrs.first()?,
                        pin: g.info.fingerprint,
                    })
                });
                if let Some(mode) = target {
                    let opts = Options { mode, ..options(s) };
                    start(&mut menu, &mut switch, opts);
                }
            }
            Item::Back => menu.back(),
            Item::Resume => menu.close(),
            Item::MainMenu => {
                switch.0 = Some((Options::backdrop(session::time_seed()), Screen::Menu));
                menu.open(Page::Main);
            }
        }
    }
    if *settings != before {
        settings.save();
    }
}

/// A match from the menu's settings (the mode filled in by the caller).
fn options(s: &Settings) -> Options {
    Options {
        mode: Mode::Solo { bots: s.bots },
        name: s.name.clone(),
        seed: session::time_seed(),
        level: s.level,
        arena: s.arena,
        rules: settings::match_rules(s),
        autoplay: false,
    }
}

fn start(menu: &mut Menu, switch: &mut Switch, opts: Options) {
    menu.close();
    switch.0 = Some((opts, Screen::Game));
}

/// `host`, `host:port`, `[v6]:port` or a bare IPv6 address.
pub fn parse_addr(s: &str) -> Option<std::net::SocketAddr> {
    use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Some(a);
    }
    if let Ok(ip) = s.parse::<IpAddr>() {
        return Some(SocketAddr::new(ip, net::DEFAULT_PORT));
    }
    let with_port = if s.contains(':') {
        s.to_string()
    } else {
        format!("{s}:{}", net::DEFAULT_PORT)
    };
    with_port.to_socket_addrs().ok()?.next()
}

// ---------- sessions ----------

/// Swap in a new session: the old one (and any server it hosts) stops
/// first, so a new host can take the same port.
#[allow(clippy::too_many_arguments)]
pub fn switch_session(
    mut commands: Commands,
    mut switch: ResMut<Switch>,
    mut session: ResMut<Session>,
    arena: Query<Entity, With<OnArena>>,
    mut st: ResMut<SceneState>,
    mut screen: ResMut<Screen>,
    mut menu: ResMut<Menu>,
    time: Res<Time>,
) {
    let Some((opts, to)) = switch.0.take() else {
        return;
    };
    scene::clear(&mut commands, &mut st, &arena);
    session.leave();
    *screen = to;
    menu.closed_since = None;
    menu.backdrop_since = time.elapsed_secs_f64();
    *session = Session::empty(opts.clone());
    *session = Session::start(opts);
}

/// The disconnected page, the backdrop's lifecycle, and LAN discovery on
/// the join page.
pub fn watch(
    mut menu: ResMut<Menu>,
    mut switch: ResMut<Switch>,
    session: Res<Session>,
    screen: Res<Screen>,
    time: Res<Time>,
) {
    let now = time.elapsed_secs_f64();
    let closed = matches!(session.status, Status::Closed(_));
    if closed {
        menu.closed_since.get_or_insert(now);
    }
    match *screen {
        Screen::Game => {
            if closed && menu.page != Some(Page::Result) {
                menu.open(Page::Result);
            }
        }
        Screen::Menu => {
            // A fresh backdrop now and then, and if it ever stops.
            let stale = menu.closed_since.is_some_and(|t| now - t > 3.0)
                || now - menu.backdrop_since > 600.0;
            if stale && switch.0.is_none() {
                switch.0 = Some((Options::backdrop(session::time_seed()), Screen::Menu));
            }
        }
    }
    if let Some(b) = menu.browser.as_mut() {
        let found: Vec<_> = b
            .poll()
            .into_iter()
            .filter(|g| {
                g.info.major == proto::PROTOCOL_MAJOR && g.info.free > 0 && !g.addrs.is_empty()
            })
            .collect();
        menu.found = found;
    }
}

/// Run condition: a match is on screen with no menu over it.
pub fn playing(screen: Res<Screen>, menu: Res<Menu>) -> bool {
    *screen == Screen::Game && menu.page.is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_get_the_default_port() {
        let p = net::DEFAULT_PORT;
        assert_eq!(parse_addr("10.0.0.5").unwrap().port(), p);
        assert_eq!(parse_addr(" 10.0.0.5:9000 ").unwrap().port(), 9000);
        assert_eq!(parse_addr("::1").unwrap().port(), p);
        assert_eq!(parse_addr("[::1]:9001").unwrap().port(), 9001);
        assert!(parse_addr("").is_none());
        assert!(parse_addr("not an address").is_none());
    }

    #[test]
    fn steppers_clamp_and_selecting_wraps() {
        assert_eq!(step(1, -1, 1, 15), 1);
        assert_eq!(step(15, 1, 1, 15), 15);
        assert_eq!(step(15, 0, 1, 15), 1);
        assert_eq!(step(3, 0, 1, 15), 4);
        assert_eq!(cycle(&ROUNDS, 0, 1), 0);
        assert_eq!(cycle(&ARENAS, ARENAS[0], 0), ARENAS[1]);
    }

    #[test]
    fn every_page_has_a_way_out() {
        let m = Menu::new(None);
        for p in [
            Page::Main,
            Page::Race,
            Page::Host,
            Page::Join,
            Page::Settings,
            Page::Paused,
            Page::Result,
        ] {
            let it = items(p, &m, Game::Deathmatch);
            assert!(
                it.iter()
                    .any(|i| matches!(i, Item::Back | Item::Quit | Item::Resume | Item::MainMenu)),
                "{p:?}"
            );
        }
    }
}
