// SPDX-License-Identifier: GPL-3.0-or-later
//! Sounds, synthesised at startup (no sample files): Nodewright's glassy
//! bells and soft tones for the interface, plus an engine hum that rises
//! with your speed, a tick for each turn, and crashes.

use std::collections::HashMap;
use std::f32::consts::TAU;
use std::path::Path;

use bevy::audio::{AudioSinkPlayback, Volume};
use bevy::prelude::*;
use sim::{Event, Phase};

use crate::menu::Menu;
use crate::session::Session;
use crate::settings::Settings;

pub const RATE: u32 = 44_100;
const R: f32 = RATE as f32;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Sfx {
    Move,
    Select,
    Turn,
    Beep,
    Go,
    Crash,
    Out,
    RoundWin,
    RoundLose,
    MatchWin,
    SpeedUp,
    Engine,
}

impl Sfx {
    pub const ALL: [Sfx; 12] = [
        Sfx::Move,
        Sfx::Select,
        Sfx::Turn,
        Sfx::Beep,
        Sfx::Go,
        Sfx::Crash,
        Sfx::Out,
        Sfx::RoundWin,
        Sfx::RoundLose,
        Sfx::MatchWin,
        Sfx::SpeedUp,
        Sfx::Engine,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Sfx::Move => "move",
            Sfx::Select => "select",
            Sfx::Turn => "turn",
            Sfx::Beep => "beep",
            Sfx::Go => "go",
            Sfx::Crash => "crash",
            Sfx::Out => "out",
            Sfx::RoundWin => "round_win",
            Sfx::RoundLose => "round_lose",
            Sfx::MatchWin => "match_win",
            Sfx::SpeedUp => "speed_up",
            Sfx::Engine => "engine",
        }
    }

    /// The shortest gap between two plays, in seconds.
    fn gap(self) -> f64 {
        match self {
            Sfx::Turn => 0.02,
            Sfx::Crash => 0.06,
            _ => 0.04,
        }
    }

    fn level(self) -> f32 {
        match self {
            Sfx::Move => 0.35,
            Sfx::Select => 0.5,
            Sfx::Turn => 0.45,
            Sfx::Crash => 0.55,
            Sfx::Engine => 0.3,
            _ => 0.7,
        }
    }

    /// The samples, mono at [`RATE`].
    pub fn render(self) -> Vec<f32> {
        match self {
            Sfx::Move => {
                let mut b = Buf::new(0.18);
                b.bell(0.0, 1568.0, 0.6, 0.05, 1.2);
                b.finish(0.5)
            }
            Sfx::Select => {
                let mut b = Buf::new(0.4);
                b.bell(0.0, 1046.5, 0.7, 0.08, 1.6);
                b.bell(0.06, 1568.0, 0.5, 0.09, 1.4);
                b.finish(0.6)
            }
            Sfx::Turn => {
                // A short mechanical click with a little pitch.
                let mut b = Buf::new(0.06);
                b.noise(0.0, 0.03, 0.9, 0.0005, 0.006, 6000.0, 2500.0, 7);
                b.tone(
                    0.0,
                    0.05,
                    1900.0,
                    1200.0,
                    Wave::Triangle,
                    0.5,
                    0.0008,
                    0.012,
                );
                b.finish(0.6)
            }
            Sfx::Beep => {
                let mut b = Buf::new(0.22);
                b.tone(0.0, 0.2, 660.0, 660.0, Wave::Soft, 0.8, 0.004, 0.09);
                b.lowpass(5000.0);
                b.finish(0.6)
            }
            Sfx::Go => {
                let mut b = Buf::new(0.55);
                b.tone(0.0, 0.5, 1320.0, 1320.0, Wave::Soft, 0.8, 0.004, 0.2);
                b.bell(0.0, 1320.0, 0.4, 0.15, 1.5);
                b.lowpass(7000.0);
                b.finish(0.7)
            }
            Sfx::Crash => {
                let mut b = Buf::new(0.9);
                b.noise(0.0, 0.85, 1.0, 0.002, 0.18, 7000.0, 300.0, 11);
                b.tone(0.0, 0.5, 140.0, 40.0, Wave::Soft, 0.7, 0.003, 0.15);
                b.finish(0.8)
            }
            Sfx::Out => {
                let mut b = Buf::new(1.3);
                b.noise(0.0, 1.2, 1.0, 0.002, 0.28, 9000.0, 200.0, 23);
                b.tone(0.0, 0.9, 120.0, 30.0, Wave::Soft, 1.0, 0.003, 0.3);
                b.tone(0.1, 0.8, 880.0, 220.0, Wave::Sine, 0.25, 0.01, 0.25);
                b.finish(0.9)
            }
            Sfx::RoundWin => {
                let mut b = Buf::new(1.2);
                for (k, f) in [783.99, 1046.5, 1318.5, 1568.0].into_iter().enumerate() {
                    b.bell(k as f32 * 0.09, f, 0.6, 0.25, 1.6);
                }
                b.finish(0.75)
            }
            Sfx::RoundLose => {
                let mut b = Buf::new(0.9);
                b.tone(0.0, 0.3, 523.25, 493.88, Wave::Triangle, 0.7, 0.01, 0.2);
                b.tone(0.25, 0.6, 392.0, 349.23, Wave::Triangle, 0.7, 0.01, 0.3);
                b.lowpass(3000.0);
                b.finish(0.6)
            }
            Sfx::MatchWin => {
                let mut b = Buf::new(2.4);
                for (k, f) in [523.25, 659.25, 783.99, 1046.5, 1318.5]
                    .into_iter()
                    .enumerate()
                {
                    b.bell(k as f32 * 0.11, f, 0.6, 0.5, 1.8);
                }
                b.bell(0.6, 2093.0, 0.4, 0.6, 1.2);
                b.finish(0.8)
            }
            Sfx::SpeedUp => {
                // Two rising sweeps, the second higher: it only gets faster.
                let mut b = Buf::new(0.75);
                b.tone(0.0, 0.28, 330.0, 660.0, Wave::Triangle, 0.6, 0.006, 0.08);
                b.tone(0.3, 0.4, 440.0, 990.0, Wave::Triangle, 0.7, 0.006, 0.16);
                b.lowpass(4500.0);
                b.finish(0.65)
            }
            Sfx::Engine => engine(),
        }
    }
}

/// A seamless half-second loop: every partial and the throb complete whole
/// cycles in it, so it repeats without a click. Its pitch follows your
/// speed (the player's speed setting).
fn engine() -> Vec<f32> {
    let n = RATE as usize / 2;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let t = i as f32 / R;
        let throb = 1.0 + 0.18 * (TAU * 16.0 * t).sin();
        let base = (3.0 * (TAU * 56.0 * t).sin()).tanh() * 0.55;
        let second = (TAU * 112.0 * t + 0.4).sin() * 0.3;
        let whine = (TAU * 448.0 * t).sin() * 0.08;
        out.push((base + second + whine) * throb);
    }
    // A low-pass, run round the loop once first so it starts where it
    // ends (no click at the seam).
    let a = 1.0 - (-TAU * 1800.0 / R).exp();
    let mut y = 0.0;
    for &s in &out {
        y += a * (s - y);
    }
    for s in &mut out {
        y += a * (*s - y);
        *s = y;
    }
    let peak = out.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    let k = if peak > 0.0 { 0.8 / peak } else { 0.0 };
    for s in &mut out {
        *s *= k;
    }
    out
}

#[derive(Clone, Copy)]
enum Wave {
    Sine,
    Triangle,
    /// A rounded square: buzzier than a sine, without a square's harshness.
    Soft,
}

/// A buffer the recipes mix into.
struct Buf(Vec<f32>);

impl Buf {
    fn new(secs: f32) -> Buf {
        Buf(vec![0.0; (secs * R) as usize])
    }

    fn add(&mut self, i: usize, v: f32) {
        if let Some(s) = self.0.get_mut(i) {
            *s += v;
        }
    }

    /// A struck bell: FM whose brightness fades faster than the tone.
    fn bell(&mut self, start: f32, freq: f32, amp: f32, decay: f32, bright: f32) {
        let s0 = (start * R) as usize;
        let n = (decay * 7.0 * R) as usize;
        for i in 0..n {
            let t = i as f32 / R;
            let env = (1.0 - (-t / 0.002).exp()) * (-t / decay).exp();
            let index = bright * (-t / (decay * 0.3)).exp();
            let m = (TAU * freq * 3.5 * t).sin() * index;
            self.add(s0 + i, amp * env * (TAU * freq * t + m).sin());
        }
    }

    /// A tone gliding from `f0` to `f1` Hz over `dur` seconds.
    #[allow(clippy::too_many_arguments)]
    fn tone(
        &mut self,
        start: f32,
        dur: f32,
        f0: f32,
        f1: f32,
        wave: Wave,
        amp: f32,
        attack: f32,
        decay: f32,
    ) {
        let s0 = (start * R) as usize;
        let n = (dur * R) as usize;
        let mut phase = 0.0f32;
        for i in 0..n {
            let t = i as f32 / R;
            let f = f0 * (f1 / f0).powf(t / dur);
            phase = (phase + f / R).fract();
            let x = match wave {
                Wave::Sine => (TAU * phase).sin(),
                Wave::Triangle => 1.0 - 4.0 * (phase - 0.5).abs(),
                Wave::Soft => (3.0 * (TAU * phase).sin()).tanh(),
            };
            let tail = ((dur - t) / 0.005).min(1.0);
            let env = (t / attack).min(1.0) * (-(t - attack).max(0.0) / decay).exp() * tail;
            self.add(s0 + i, amp * env * x);
        }
    }

    /// White noise through a low-pass sweeping from `c0` to `c1` Hz.
    #[allow(clippy::too_many_arguments)]
    fn noise(
        &mut self,
        start: f32,
        dur: f32,
        amp: f32,
        attack: f32,
        decay: f32,
        c0: f32,
        c1: f32,
        seed: u32,
    ) {
        let s0 = (start * R) as usize;
        let n = (dur * R) as usize;
        let mut state = seed.wrapping_mul(747_796_405).wrapping_add(2_891_336_453);
        let mut y = 0.0f32;
        for i in 0..n {
            let t = i as f32 / R;
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let x = (state >> 8) as f32 / (1u32 << 23) as f32 - 1.0;
            let cut = c0 * (c1 / c0).powf(t / dur);
            y += (1.0 - (-TAU * cut / R).exp()) * (x - y);
            let tail = ((dur - t) / 0.005).min(1.0);
            let env = (t / attack).min(1.0) * (-(t - attack).max(0.0) / decay).exp() * tail;
            self.add(s0 + i, amp * env * y);
        }
    }

    /// A one-pole low-pass over the whole buffer.
    fn lowpass(&mut self, cut: f32) {
        let a = 1.0 - (-TAU * cut / R).exp();
        let mut y = 0.0;
        for s in &mut self.0 {
            y += a * (*s - y);
            *s = y;
        }
    }

    /// Scaled to `peak`, with the very end faded out.
    fn finish(mut self, peak: f32) -> Vec<f32> {
        let max = self.0.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let k = if max > 0.0 { peak / max } else { 0.0 };
        let n = self.0.len();
        let fade = (0.003 * R) as usize;
        for (i, s) in self.0.iter_mut().enumerate() {
            let left = n - i;
            *s *= k * (left as f32 / fade as f32).min(1.0);
        }
        self.0
    }
}

/// 16-bit mono PCM in a WAV container.
pub fn wav(samples: &[f32]) -> Vec<u8> {
    let data = u32::try_from(samples.len() * 2).unwrap_or(u32::MAX);
    let mut b = Vec::with_capacity(44 + samples.len() * 2);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&RATE.to_le_bytes());
    b.extend_from_slice(&(RATE * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    b
}

/// Saves every sound as `DIR/NAME.wav`.
pub fn write_all(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    for s in Sfx::ALL {
        std::fs::write(dir.join(format!("{}.wav", s.name())), wav(&s.render()))?;
    }
    Ok(())
}

#[derive(Resource)]
pub struct Sounds(Vec<Handle<AudioSource>>);

#[derive(Resource, Default)]
pub struct SoundQueue(pub Vec<Sfx>);

#[derive(Component)]
pub struct EngineHum;

/// Renders the sounds (when there's audio output at all) and starts the
/// engine loop, silent until you ride.
pub fn setup(mut commands: Commands, sources: Option<ResMut<Assets<AudioSource>>>) {
    let Some(mut sources) = sources else {
        return;
    };
    let handles: Vec<_> = Sfx::ALL
        .iter()
        .map(|s| {
            sources.add(AudioSource {
                bytes: wav(&s.render()).into(),
            })
        })
        .collect();
    commands.spawn((
        AudioPlayer::new(handles[Sfx::Engine as usize].clone()),
        PlaybackSettings::LOOP.with_volume(Volume::Linear(0.0)),
        EngineHum,
    ));
    commands.insert_resource(Sounds(handles));
}

/// Plays what's queued, keeping each sound to its rate.
#[allow(clippy::too_many_arguments)]
pub fn play(
    mut commands: Commands,
    sounds: Option<Res<Sounds>>,
    settings: Res<Settings>,
    suspended: Res<crate::Suspended>,
    mut queue: ResMut<SoundQueue>,
    time: Res<Time>,
    mut last: Local<HashMap<Sfx, f64>>,
) {
    let wanted = std::mem::take(&mut queue.0);
    let Some(sounds) = sounds else { return };
    if settings.volume == 0 || suspended.0 {
        return;
    }
    let now = time.elapsed_secs_f64();
    for sfx in wanted {
        if last.get(&sfx).is_some_and(|t| now - t < sfx.gap()) {
            continue;
        }
        last.insert(sfx, now);
        commands.spawn((
            AudioPlayer::new(sounds.0[sfx as usize].clone()),
            PlaybackSettings::DESPAWN.with_volume(Volume::Linear(sfx.level())),
        ));
    }
}

fn sync_sink_mute<S: AudioSinkPlayback>(sink: &mut S, suspended: bool, suspended_changed: bool) {
    if suspended {
        if !sink.is_muted() {
            sink.mute();
        }
    } else if suspended_changed && sink.is_muted() {
        sink.unmute();
    }
}

/// The volume setting, on a curve that sounds even across its steps. While
/// suspended in the background, active sinks are muted (including any created
/// while suspended, and the persistent engine loop even on a joined client)
/// and `GlobalVolume` is zeroed so new playback starts silent; both restore
/// on resume.
pub fn volume(
    settings: Res<Settings>,
    suspended: Res<crate::Suspended>,
    global: Option<ResMut<GlobalVolume>>,
    mut sinks: Query<&mut AudioSink>,
) {
    let suspended_changed = suspended.is_changed();
    if suspended.0 || suspended_changed {
        for mut sink in &mut sinks {
            sync_sink_mute(&mut *sink, suspended.0, suspended_changed);
        }
    }
    let Some(mut global) = global else { return };
    if settings.is_changed() || suspended_changed {
        let v = if suspended.0 {
            0.0
        } else {
            let s = f32::from(settings.volume) / 10.0;
            s * s
        };
        global.volume = Volume::Linear(v);
    }
}

/// The engine follows your speed, and grinding a wall makes it louder.
/// Silent while paused, reconnecting, or suspended in the background.
pub fn engine_hum(
    s: Res<Session>,
    suspended: Res<crate::Suspended>,
    mut sinks: Query<&mut AudioSink, With<EngineHum>>,
) {
    let mine = (!s.held() && !suspended.0)
        .then(|| s.you())
        .flatten()
        .and_then(|p| {
            let w = s.world()?;
            let c = w.cycles.get(usize::from(p))?;
            let on = c.alive && matches!(w.phase, Phase::Race | Phase::Countdown { .. });
            on.then(|| (c.speed as f32 / w.tuned().speed.max(1) as f32, c.grind > 0))
        });
    for mut sink in &mut sinks {
        let (vol, speed) = match mine {
            Some((k, grind)) => (
                Sfx::Engine.level() * if grind { 1.6 } else { 1.0 },
                (0.55 + 0.45 * k).clamp(0.4, 2.5),
            ),
            None => (0.0, 1.0),
        };
        sink.set_volume(Volume::Linear(vol));
        if (sink.speed() - speed).abs() > 0.005 {
            sink.set_speed(speed);
        }
    }
}

/// What the listener remembers between frames.
#[derive(Default)]
pub struct Heard {
    page: Option<crate::menu::Page>,
    focus: usize,
    count: Option<u32>,
}

/// Turns the match's events and the menu's movement into sounds.
pub fn listen(
    s: Res<Session>,
    menu: Res<Menu>,
    mut queue: ResMut<SoundQueue>,
    mut heard: Local<Heard>,
) {
    if menu.page != heard.page {
        if menu.page.is_some() && heard.page.is_some() {
            queue.0.push(Sfx::Select);
        }
        heard.page = menu.page;
        heard.focus = menu.focus();
    } else if menu.page.is_some() && menu.focus() != heard.focus {
        heard.focus = menu.focus();
        queue.0.push(Sfx::Move);
    }
    let me = s.you();
    for &(_, ev) in &s.events {
        match ev {
            Event::Go => queue.0.push(Sfx::Go),
            Event::Respawned { player } if Some(player) == me => queue.0.push(Sfx::Go),
            Event::Turned { player } if Some(player) == me => queue.0.push(Sfx::Turn),
            Event::Crashed { player, .. } if Some(player) == me => queue.0.push(Sfx::Out),
            Event::Crashed { .. } => queue.0.push(Sfx::Crash),
            Event::RoundOver { winner } if me.is_some() => queue.0.push(if winner == me {
                Sfx::RoundWin
            } else {
                Sfx::RoundLose
            }),
            Event::MatchOver { winner } if me.is_some() && winner == me => {
                queue.0.push(Sfx::MatchWin)
            }
            Event::SpeedUp => queue.0.push(Sfx::SpeedUp),
            _ => {}
        }
    }
    // Countdown beeps, one a second.
    let count = s.world().and_then(|w| match w.phase {
        Phase::Countdown { until } if me.is_some() => Some(
            until
                .saturating_sub(w.tick)
                .div_ceil(w.rules.tick_hz.max(1)),
        ),
        _ => None,
    });
    if count != heard.count {
        if count.is_some_and(|c| c > 0) {
            queue.0.push(Sfx::Beep);
        }
        heard.count = count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_sound_is_short_clean_and_audible() {
        for s in Sfx::ALL {
            let v = s.render();
            assert!(!v.is_empty() && v.len() < RATE as usize * 3, "{s:?}");
            let peak = v.iter().fold(0.0f32, |m, x| m.max(x.abs()));
            assert!(peak > 0.2 && peak <= 1.0, "{s:?} peaks at {peak}");
            assert!(v.iter().all(|x| x.is_finite()), "{s:?}");
        }
    }

    #[test]
    fn the_engine_loops_without_a_click() {
        let v = engine();
        let (a, b) = (v[0], v[v.len() - 1]);
        assert!((a - b).abs() < 0.08, "loop seam jumps from {b} to {a}");
    }

    #[test]
    fn wav_files_have_a_valid_header() {
        let w = wav(&[0.0, 0.5, -0.5]);
        assert_eq!(&w[0..4], b"RIFF");
        assert_eq!(&w[8..12], b"WAVE");
        assert_eq!(w.len(), 44 + 6);
    }

    struct FakeSink {
        actual: f32,
        managed: Option<Volume>,
    }

    impl FakeSink {
        fn new(volume: f32) -> Self {
            Self {
                actual: volume,
                managed: None,
            }
        }
    }

    impl AudioSinkPlayback for FakeSink {
        fn volume(&self) -> Volume {
            self.managed.unwrap_or(Volume::Linear(self.actual))
        }
        fn set_volume(&mut self, volume: Volume) {
            if self.is_muted() {
                self.managed = Some(volume);
            } else {
                self.actual = volume.to_linear();
            }
        }
        fn speed(&self) -> f32 {
            1.0
        }
        fn set_speed(&self, _: f32) {}
        fn play(&self) {}
        fn position(&self) -> std::time::Duration {
            std::time::Duration::ZERO
        }
        fn try_seek(&self, _: std::time::Duration) -> Result<(), bevy::audio::SeekError> {
            Ok(())
        }
        fn pause(&self) {}
        fn is_paused(&self) -> bool {
            false
        }
        fn stop(&self) {}
        fn empty(&self) -> bool {
            false
        }
        fn is_muted(&self) -> bool {
            self.managed.is_some()
        }
        fn mute(&mut self) {
            self.managed = Some(self.volume());
            self.actual = 0.0;
        }
        fn unmute(&mut self) {
            if let Some(v) = self.managed.take() {
                self.actual = v.to_linear();
            }
        }
    }

    #[test]
    fn suspend_mutes_active_sinks_even_across_set_volume_and_restores_on_resume() {
        let mut engine = FakeSink::new(0.3);
        sync_sink_mute(&mut engine, true, true);
        assert!(engine.is_muted());
        assert_eq!(engine.actual, 0.0);

        // `engine_hum` updating volume while suspended must not unmute the sink.
        engine.set_volume(Volume::Linear(0.48));
        assert!(engine.is_muted());
        assert_eq!(engine.actual, 0.0);

        // A sink created while already suspended (unchanged flag) is muted too.
        let mut late = FakeSink::new(0.7);
        sync_sink_mute(&mut late, true, false);
        assert!(late.is_muted());
        assert_eq!(late.actual, 0.0);

        // Resume restores the latest intended volume on every sink.
        sync_sink_mute(&mut engine, false, true);
        sync_sink_mute(&mut late, false, true);
        assert!(!engine.is_muted());
        assert_eq!(engine.actual, 0.48);
        assert!(!late.is_muted());
        assert_eq!(late.actual, 0.7);
    }

    #[test]
    fn play_skips_spawning_effects_while_suspended() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .insert_resource(Settings::default())
            .insert_resource(crate::Suspended(true))
            .insert_resource(Assets::<AudioSource>::default())
            .init_resource::<SoundQueue>()
            .add_systems(Startup, setup)
            .add_systems(Update, play);
        // `setup` spawns the persistent EngineHum player; `play` must not add
        // a one-shot effect while suspended.
        app.world_mut()
            .resource_mut::<SoundQueue>()
            .0
            .push(Sfx::MatchWin);
        app.update();
        assert_eq!(
            app.world_mut()
                .query::<&AudioPlayer<AudioSource>>()
                .iter(app.world())
                .count(),
            1
        );

        app.world_mut().resource_mut::<crate::Suspended>().0 = false;
        app.world_mut()
            .resource_mut::<SoundQueue>()
            .0
            .push(Sfx::MatchWin);
        app.update();
        assert_eq!(
            app.world_mut()
                .query::<&AudioPlayer<AudioSource>>()
                .iter(app.world())
                .count(),
            2
        );
    }
}
