// SPDX-License-Identifier: GPL-3.0-or-later
//! Player settings and the last match setup, kept between runs in a small
//! `key = value` text file in the platform's config folder.

use std::path::PathBuf;

use bevy::prelude::*;

/// How frames reach the screen. Uncapped shows each frame the moment it's
/// done (lowest latency, may tear); Smooth replaces queued frames with the
/// newest without tearing (mailbox, where the driver has it); VSync waits
/// for the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pacing {
    Uncapped,
    Smooth,
    Vsync,
}

impl Pacing {
    pub const ALL: [Pacing; 3] = [Pacing::Uncapped, Pacing::Smooth, Pacing::Vsync];
    pub fn name(self) -> &'static str {
        match self {
            Pacing::Uncapped => "Uncapped",
            Pacing::Smooth => "Smooth",
            Pacing::Vsync => "VSync",
        }
    }
    fn key(self) -> &'static str {
        match self {
            Pacing::Uncapped => "uncapped",
            Pacing::Smooth => "smooth",
            Pacing::Vsync => "vsync",
        }
    }
}

/// The camera while riding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CamMode {
    /// Low behind the rider, turning with it.
    Chase,
    /// High behind the rider, turning with it.
    High,
    /// Straight down, north up.
    Overhead,
}

impl CamMode {
    pub const ALL: [CamMode; 3] = [CamMode::Chase, CamMode::High, CamMode::Overhead];
    pub fn name(self) -> &'static str {
        match self {
            CamMode::Chase => "Chase",
            CamMode::High => "High chase",
            CamMode::Overhead => "Overhead",
        }
    }
    fn key(self) -> &'static str {
        match self {
            CamMode::Chase => "chase",
            CamMode::High => "high",
            CamMode::Overhead => "overhead",
        }
    }
    pub fn next(self) -> CamMode {
        let i = CamMode::ALL.iter().position(|&m| m == self).unwrap_or(0);
        CamMode::ALL[(i + 1) % CamMode::ALL.len()]
    }
}

#[derive(Resource, Clone, Debug, PartialEq)]
pub struct Settings {
    pub name: String,
    /// Sound volume, 0 (off) to 10.
    pub volume: u8,
    pub camera: CamMode,
    pub bloom: bool,
    pub shadows: bool,
    pub pacing: Pacing,
    pub fullscreen: bool,
    /// Bevy's pipelined rendering: more frames per second for one more
    /// frame of latency. Takes effect on the next start.
    pub pipelined: bool,
    /// Quick race: bots, and how good they are (hosting uses the level too).
    pub bots: usize,
    pub level: ai::Level,
    /// Arena side (cells, for up to four riders).
    pub arena: u32,
    /// Round wins to take a match (0: no end).
    pub rounds: u16,
    /// Hosting: people (including this player) and bots.
    pub humans: usize,
    pub host_bots: usize,
    /// The last address typed on the join page.
    pub address: String,
}

pub const ARENAS: [u32; 5] = [96, 128, 160, 224, 320];
pub const ROUNDS: [u16; 5] = [3, 5, 7, 10, 0];
pub const NAME_MAX: usize = 20;

impl Default for Settings {
    fn default() -> Self {
        let name = ["USER", "USERNAME"]
            .iter()
            .find_map(|k| std::env::var(k).ok())
            .filter(|n| !n.is_empty() && n != "root")
            .unwrap_or_else(|| "Rider".into());
        Settings {
            name: name.chars().take(NAME_MAX).collect(),
            volume: 7,
            camera: CamMode::Chase,
            bloom: true,
            shadows: true,
            pacing: Pacing::Smooth,
            fullscreen: false,
            pipelined: false,
            bots: 3,
            level: ai::Level::Normal,
            arena: 160,
            rounds: 5,
            humans: 2,
            host_bots: 2,
            address: String::new(),
        }
    }
}

/// Where settings live. `WAKELINE_CONFIG` names a folder to use instead
/// (tests, portable installs).
fn path() -> Option<PathBuf> {
    let env = |k: &str| {
        std::env::var_os(k)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dir = if let Some(d) = env("WAKELINE_CONFIG") {
        d
    } else if cfg!(windows) {
        env("APPDATA")?.join("Wakeline")
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support/Wakeline")
    } else {
        env("XDG_CONFIG_HOME")
            .or_else(|| env("HOME").map(|h| h.join(".config")))?
            .join("wakeline")
    };
    Some(dir.join("settings.txt"))
}

impl Settings {
    /// The saved settings, or the defaults for anything missing or unreadable.
    pub fn load() -> Settings {
        let text = path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        Settings::parse(&text)
    }

    pub fn parse(text: &str) -> Settings {
        let mut s = Settings::default();
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else {
                continue;
            };
            let (k, v) = (k.trim(), v.trim());
            let flag = v == "true";
            match k {
                "name" if !v.is_empty() => s.name = v.chars().take(NAME_MAX).collect(),
                "volume" => s.volume = v.parse().unwrap_or(s.volume).min(10),
                "camera" => {
                    s.camera = CamMode::ALL
                        .into_iter()
                        .find(|m| m.key() == v)
                        .unwrap_or(s.camera)
                }
                "bloom" => s.bloom = flag,
                "shadows" => s.shadows = flag,
                "pacing" => {
                    s.pacing = Pacing::ALL
                        .into_iter()
                        .find(|m| m.key() == v)
                        .unwrap_or(s.pacing)
                }
                "fullscreen" => s.fullscreen = flag,
                "pipelined" => s.pipelined = flag,
                "bots" => s.bots = v.parse().unwrap_or(s.bots).clamp(1, 15),
                "level" => {
                    s.level = ai::Level::ALL
                        .into_iter()
                        .find(|l| l.name().eq_ignore_ascii_case(v))
                        .unwrap_or(s.level)
                }
                "arena" => {
                    s.arena = v
                        .parse()
                        .ok()
                        .filter(|n| ARENAS.contains(n))
                        .unwrap_or(s.arena)
                }
                "rounds" => {
                    s.rounds = v
                        .parse()
                        .ok()
                        .filter(|n| ROUNDS.contains(n))
                        .unwrap_or(s.rounds)
                }
                "humans" => s.humans = v.parse().unwrap_or(s.humans).clamp(1, 16),
                "host_bots" => s.host_bots = v.parse().unwrap_or(s.host_bots).min(15),
                "address" => s.address = v.chars().take(64).collect(),
                _ => {}
            }
        }
        s
    }

    pub fn to_text(&self) -> String {
        format!(
            "# Wakeline settings\nname = {}\nvolume = {}\ncamera = {}\nbloom = {}\nshadows = {}\npacing = {}\nfullscreen = {}\npipelined = {}\nbots = {}\nlevel = {}\narena = {}\nrounds = {}\nhumans = {}\nhost_bots = {}\naddress = {}\n",
            self.name,
            self.volume,
            self.camera.key(),
            self.bloom,
            self.shadows,
            self.pacing.key(),
            self.fullscreen,
            self.pipelined,
            self.bots,
            self.level.name().to_ascii_lowercase(),
            self.arena,
            self.rounds,
            self.humans,
            self.host_bots,
            self.address
        )
    }

    /// Save, replacing the file in one step. Errors are reported, not fatal.
    pub fn save(&self) {
        let Some(p) = path() else { return };
        let write = || -> std::io::Result<()> {
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir)?;
            }
            let tmp = p.with_extension("txt.new");
            std::fs::write(&tmp, self.to_text())?;
            std::fs::rename(&tmp, &p)
        };
        if let Err(e) = write() {
            warn!("couldn't save settings to {}: {e}", p.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_round_trip_and_bad_values_fall_back() {
        let s = Settings {
            name: "Ada".into(),
            volume: 3,
            camera: CamMode::Overhead,
            pacing: Pacing::Uncapped,
            bots: 7,
            level: ai::Level::Hard,
            arena: 224,
            rounds: 0,
            humans: 4,
            host_bots: 2,
            address: "192.168.1.20:47430".into(),
            ..Settings::default()
        };
        assert_eq!(Settings::parse(&s.to_text()), s);
        let odd = Settings::parse("arena = 13\nbots = 99\ncamera = nope\nname =\nvolume = 40\n");
        let d = Settings::default();
        assert_eq!(
            (odd.arena, odd.bots, odd.camera, odd.name, odd.volume),
            (d.arena, 15, d.camera, d.name, 10)
        );
    }
}
